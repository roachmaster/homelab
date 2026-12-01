//! Bindings for features/saga_external_phases.feature.
//! The external phase machine (ExternalWorkflowStore::step)
//! driven over the saga harness: admission, the trusted
//! source action, plan review, implementation, candidate
//! preparation, code review, Jenkins verification, and the
//! merge - with the delivery daemon's action completions
//! scripted into the shared store the way they land in
//! production.

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::artifact_identity::{VerificationIdentity, VerificationPolicySnapshot};
use forge_work::canonical::{canonical_json, sha256_hex};
use forge_work::external_tx::ExternalTxFactory;
use forge_work::external_workflow::{ExternalProfileInfo, ExternalWorkflowStore};
use forge_work::flow_config::{
    ExternalWorkflowPolicy, NativePolicyRef, RecipeCatalog, ResolvedRecipe, EXTERNAL_POLICY_ID,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

#[path = "saga_harness.rs"]
mod saga_harness;
use saga_harness::{shared_db, ExternalSagaTxFactory, SharedDb};

const PROJECT: &str = "homelab";
const AUTHOR: &str = "muse-db-primary";
const REVIEWER: &str = "codex-reviewer";
const NATIVE_DIGEST: &str = "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CANDIDATE_COMMIT: &str = "cccccccccccccccccccccccccccccccccccccccc";
const CANDIDATE_TREE: &str = "dddddddddddddddddddddddddddddddddddddddd";
const PLAN_CONTENT: &str = "The external plan document.";

struct SagaCatalog;

impl RecipeCatalog for SagaCatalog {
    fn resolve(&self, profile: &str, mode: &str) -> Result<ResolvedRecipe, String> {
        if profile == REVIEWER {
            Ok(ResolvedRecipe {
                resource_profile: "forge-coding-v10".to_string(),
                policy_digest: NATIVE_DIGEST.to_string(),
                backend: "codex".to_string(),
                document: json!({"backend": "codex", "mode": mode, "model": "codex-primary"}),
                digest: format!("reviewer-{mode}"),
            })
        } else {
            Ok(ResolvedRecipe {
                resource_profile: EXTERNAL_POLICY_ID.to_string(),
                policy_digest: "author-policy".to_string(),
                backend: "external-db".to_string(),
                document: json!({"backend": "external-db", "mode": mode, "model": "external"}),
                digest: format!("author-{mode}"),
            })
        }
    }
}

fn external_store(db: &SharedDb) -> ExternalWorkflowStore {
    let policy = ExternalWorkflowPolicy::new(
        AUTHOR,
        REVIEWER,
        3,
        3,
        true,
        "merge",
        "forge-external-autonomy-v1",
    )
    .expect("policy fixture is valid");
    let mut policies = BTreeMap::new();
    policies.insert(PROJECT.to_string(), policy);
    let mut profiles = BTreeMap::new();
    profiles.insert(
        AUTHOR.to_string(),
        ExternalProfileInfo {
            execution_enabled: true,
            branch: Some("feature/muse".to_string()),
        },
    );
    profiles.insert(
        REVIEWER.to_string(),
        ExternalProfileInfo {
            execution_enabled: true,
            branch: None,
        },
    );
    ExternalWorkflowStore::new(
        "saga-harness".to_string(),
        policies,
        Arc::new(SagaCatalog),
        NativePolicyRef {
            policy_id: "forge-coding-v10".to_string(),
            policy_digest: NATIVE_DIGEST.to_string(),
        },
        Arc::new(ExternalSagaTxFactory { db: db.clone() }),
        profiles,
        "content-v2".to_string(),
        false,
        None,
        None,
        None,
    )
}

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    root_task: Option<Uuid>,
    workflow_id: Option<Uuid>,
    verify_error: Option<String>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("the saga store is seeded")
    }

    fn tick(&self) -> Result<(), String> {
        let store = external_store(&self.db());
        store.run_once().map_err(|error| error.to_string())?;
        Ok(())
    }

    fn workflow(&self) -> Value {
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows
            .values()
            .next()
            .cloned()
            .expect("one workflow exists")
    }

    fn assignment_for(&self, task_id: Uuid) -> Uuid {
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.assignments
            .values()
            .find(|row| row["task_id"] == json!(task_id.to_string()))
            .and_then(|row| {
                row["assignment_id"]
                    .as_str()
                    .or_else(|| row["id"].as_str())
                    .and_then(|text| Uuid::parse_str(text).ok())
            })
            .expect("the task has an assignment")
    }

    fn admit(&mut self) -> Result<(), String> {
        let db = self.db();
        let root = Uuid::new_v4();
        self.root_task = Some(root);
        db.lock().unwrap_or_else(|p| p.into_inner()).tasks.insert(
            root.to_string(),
            json!({
                "id": root.to_string(),
                "project_alias": PROJECT,
                "agent_profile": AUTHOR,
                "mode": "plan",
                "status": "queued",
                "latest_attempt_id": Value::Null,
                "prompt": "Plan the external saga work.",
                "acceptance_criteria": "The plan is complete.",
                "base_revision": BASE,
                "revision": 1,
            }),
        );
        let store = external_store(&db);
        let factory = ExternalSagaTxFactory { db: db.clone() };
        factory
            .run(false, &mut |tx| {
                store.admit(tx, PROJECT, root).map(|_| Value::Null)
            })
            .map_err(|error| error.to_string())?;
        self.workflow_id = Some(
            self.workflow()["workflow_id"]
                .as_str()
                .and_then(|text| Uuid::parse_str(text).ok())
                .expect("the workflow has an id"),
        );
        Ok(())
    }

    /// The delivery daemon finishes the pending action of
    /// `kind` with the scripted terminal status and result.
    fn finish_action(&self, kind: &str, status: &str, result: Value) {
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        let action = db
            .actions
            .values_mut()
            .find(|row| row["kind"] == json!(kind) && row["status"] == json!("queued"))
            .expect("a queued action of the kind exists");
        action["status"] = json!(status);
        action["result"] = result;
    }

    /// The delivery daemon completes the pending action of
    /// `kind` with the scripted result.
    fn complete_action(&self, kind: &str, result: Value) {
        self.finish_action(kind, "completed", result);
    }

    fn publish_artifact(&self, task_id: Uuid, content: &str) {
        let assignment = self.assignment_for(task_id);
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(task) = db.tasks.get_mut(&task_id.to_string()) {
            task["status"] = json!("awaiting_review");
        }
        db.ext_artifacts.insert(
            task_id.to_string(),
            json!({
                "assignment_id": assignment.to_string(),
                "sha256": sha256_hex(content.as_bytes()),
                "content": content,
            }),
        );
    }

    /// The reviewer publishes the bound verdict for the
    /// active review: its native attempt lands with the
    /// verdict as chunk-verified result content.
    fn publish_verdict(&self, decision: &str) {
        let (review, critic_id) = {
            let db = self.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let review = db
                .reviews
                .values()
                .find(|row| row["status"] == json!("reviewing"))
                .cloned()
                .expect("an active review exists");
            let critic = review["reviewer_task_id"]
                .as_str()
                .and_then(|text| Uuid::parse_str(text).ok())
                .expect("the review names its reviewer task");
            (review, critic)
        };
        let target: Value =
            serde_json::from_str(review["target_json"].as_str().expect("target text"))
                .expect("the target parses");
        let findings = if decision == "revise" {
            json!([{
                "finding_id": "F-1",
                "category": "scope",
                "summary": "The plan omits the migration step.",
                "status": "open",
            }])
        } else {
            json!([])
        };
        let verdict = json!({
            "version": 1,
            "workflow_id": target["workflow_id"],
            "review_id": target["review_id"],
            "reviewer_task_id": target["reviewer_task_id"],
            "source_assignment_id": target["source_assignment_id"],
            "source_sha256": target["source_sha256"],
            "context_sha256": review["target_sha256"],
            "target_kind": target["target_kind"],
            "decision": decision,
            "summary": if decision == "revise" {
                "The plan needs another round."
            } else {
                "The artifact is sound."
            },
            "findings": findings,
            "attested_finding_ids": [],
        });
        let verdict_raw = serde_json::to_string(&verdict).expect("verdict serializes");
        let attempt_id = Uuid::new_v4();
        let receipt_id = Uuid::new_v4();
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        let (revision, unit) = {
            let critic = db
                .tasks
                .get_mut(&critic_id.to_string())
                .expect("the reviewer task exists");
            critic["status"] = json!("awaiting_review");
            critic["latest_attempt_id"] = json!(attempt_id.to_string());
            (
                critic["revision"].as_i64().unwrap_or(1),
                "forge-attempt-review.service",
            )
        };
        db.attempts.insert(
            attempt_id.to_string(),
            json!({
                "id": attempt_id.to_string(),
                "attempt_id": attempt_id.to_string(),
                "task_id": critic_id.to_string(),
                "task_revision": revision,
                "unit_name": unit,
                "result_byte_count": verdict_raw.len(),
                "result_chunk_count": 1,
                "result_sha256": sha256_hex(verdict_raw.as_bytes()),
                "receipt_id": receipt_id.to_string(),
                "chunks": [verdict_raw],
                "phase": "finished",
            }),
        );
    }

    fn plan_leg(&mut self) -> Result<(), String> {
        // The author publishes the plan; the source action
        // pins the base; the plan review is queued.
        self.publish_artifact(self.root_task.expect("root"), PLAN_CONTENT);
        self.tick()?;
        self.complete_action("source", json!({"receipt": {"base_revision": BASE}}));
        self.tick()?;
        Ok(())
    }

    fn run_to_verify_queued(&mut self) -> Result<(), String> {
        self.plan_leg()?;
        self.publish_verdict("approve");
        self.tick()?; // consume plan review -> implement queued
                      // The author returns the candidate manifest.
        let implement = self
            .db()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tasks
            .values()
            .find(|row| row["mode"] == json!("implement"))
            .and_then(|row| {
                row["id"]
                    .as_str()
                    .and_then(|text| Uuid::parse_str(text).ok())
            })
            .expect("the implementation task exists");
        let manifest = json!({
            "version": 1,
            "candidate_commit": CANDIDATE_COMMIT,
            "candidate_tree": CANDIDATE_TREE,
            "base_revision": BASE,
            "summary": "The implementation is complete.",
            "source_branch": Value::Null,
        });
        self.publish_artifact(
            implement,
            &serde_json::to_string(&manifest).expect("manifest"),
        );
        self.tick()?; // prepare action queued
                      // The delivery daemon prepares the candidate.
        let prepare_id = {
            let db = self.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            db.actions
                .values()
                .find(|row| row["kind"] == json!("prepare"))
                .and_then(|row| row["action_id"].as_str().map(str::to_string))
                .expect("the prepare action exists")
        };
        let prepare_uuid = Uuid::parse_str(&prepare_id).expect("action id parses");
        let envelope = json!({
            "domain": "forge.verification-policy",
            "version": 1,
            "policy": {"checks": ["fmt", "test"]},
        });
        let policy =
            VerificationPolicySnapshot::parse_dict(&envelope).map_err(|error| error.to_string())?;
        let artifact_digest = "a".repeat(64);
        let identity =
            VerificationIdentity::new(&artifact_digest, &policy.policy_sha256(), prepare_uuid)
                .map_err(|error| error.to_string())?;
        let candidate = json!({
            "candidate_commit": CANDIDATE_COMMIT,
            "candidate_tree": CANDIDATE_TREE,
            "integration_base": BASE,
            "diff_sha256": "d".repeat(64),
            "gate_source_sha256": "e".repeat(64),
            "gate_manifest_sha256": "f".repeat(64),
            "branch_scope": "detached",
            "protected_gate_changes": [],
            "identity_protocol": "content-v2",
            "prepare_action_id": prepare_id,
            "content_identity": {
                "version": 1,
                "artifact_id": artifact_digest,
                "base_artifact_id": "b".repeat(64),
                "policy": envelope,
                "verification": identity.to_value(),
                "verification_id": identity.verification_id(),
                "manifest_sha256": "c".repeat(64),
            },
        });
        self.complete_action("prepare", json!({"receipt": candidate}));
        self.tick()?; // candidate bound -> code review queued
        self.publish_verdict("approve");
        self.tick()?; // consume code review -> checks
        self.tick()?; // verify action queued
        Ok(())
    }

    fn full_saga(&mut self) -> Result<(), String> {
        self.run_to_verify_queued()?;
        self.complete_action(
            "verify",
            json!({"receipt": {
                "candidate_commit": CANDIDATE_COMMIT,
                "candidate_tree": CANDIDATE_TREE,
                "gate_manifest_sha256": "f".repeat(64),
                "branch_scope": "detached",
                "result": "SUCCESS",
                "cleanup_confirmed": true,
            }}),
        );
        self.tick()?; // verification consumed -> merging
        self.tick()?; // merge action queued
        self.complete_action(
            "merge",
            json!({
                "status": "merged",
                "receipt": {
                    "merge_commit": CANDIDATE_COMMIT,
                    "candidate_tree": CANDIDATE_TREE,
                    "expected_main": BASE,
                },
            }),
        );
        self.tick()?; // merge consumed -> completed
        Ok(())
    }

    fn verify_with_cleanup(
        &mut self,
        status: &str,
        result: &str,
        cleanup_confirmed: Option<bool>,
    ) -> Result<(), String> {
        self.run_to_verify_queued()?;
        let mut receipt = json!({
            "candidate_commit": CANDIDATE_COMMIT,
            "candidate_tree": CANDIDATE_TREE,
            "gate_manifest_sha256": "f".repeat(64),
            "branch_scope": "detached",
            "result": result,
        });
        if let Some(confirmed) = cleanup_confirmed {
            receipt["cleanup_confirmed"] = json!(confirmed);
        }
        self.finish_action("verify", status, json!({"receipt": receipt}));
        self.verify_error = self.tick().err();
        Ok(())
    }
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the saga harness can assemble an in-memory Forge from boot memory doubles",
            |w: &mut World, _| {
                w.db = Some(shared_db());
                Ok(())
            },
        )
        .given(
            "the external workflow can admit a plan task",
            |w: &mut World, _| w.admit(),
        )
        .when(
            "the author publishes the plan and the source action completes",
            |w: &mut World, _| w.plan_leg(),
        )
        .when("the reviewer approves the plan", |w: &mut World, _| {
            w.publish_verdict("approve");
            w.tick()
        })
        .when("the reviewer revises the plan", |w: &mut World, _| {
            w.publish_verdict("revise");
            w.tick()
        })
        .when(
            "the saga runs through plan approval, preparation, code approval, checks, and merge",
            |w: &mut World, _| w.full_saga(),
        )
        .when(
            "verification completes without confirmed process cleanup",
            |w: &mut World, _| w.verify_with_cleanup("completed", "SUCCESS", Some(false)),
        )
        .when(
            "verification fails without confirmed process cleanup",
            |w: &mut World, _| w.verify_with_cleanup("failed", "FAILURE", Some(false)),
        )
        .then("the workflow is in phase implement", |w: &mut World, _| {
            ensure(
                w.workflow()["phase"] == json!("implement"),
                "the workflow did not reach implement",
            )
        })
        .then(
            "an implementation task is queued for the author",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                ensure(
                    db.tasks.values().any(|row| {
                        row["mode"] == json!("implement")
                            && row["status"] == json!("queued")
                            && row["agent_profile"] == json!(AUTHOR)
                    }),
                    "no queued implementation task for the author",
                )
            },
        )
        .then(
            "the workflow is in phase plan revision",
            |w: &mut World, _| {
                ensure(
                    w.workflow()["phase"] == json!("plan_revision"),
                    "the workflow did not enter plan revision",
                )
            },
        )
        .then(
            "a new plan task is queued with the revision counted",
            |w: &mut World, _| {
                let workflow = w.workflow();
                ensure(
                    workflow["plan_revisions"] == json!(1),
                    "the revision was not counted",
                )?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                ensure(
                    db.tasks.values().any(|row| {
                        row["mode"] == json!("plan")
                            && row["status"] == json!("queued")
                            && row["id"] != json!(w.root_task.expect("root").to_string())
                    }),
                    "no new plan task was queued",
                )
            },
        )
        .then("the workflow is completed", |w: &mut World, _| {
            let workflow = w.workflow();
            ensure(
                workflow["phase"] == json!("completed") && workflow["enabled"] == json!(false),
                "the workflow did not complete",
            )
        })
        .then("the root task is completed", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(
                db.tasks[&w.root_task.expect("root").to_string()]["status"] == json!("completed"),
                "the root task did not complete",
            )
        })
        .then(
            "the merge receipt names the candidate commit",
            |w: &mut World, _| {
                let workflow = w.workflow();
                ensure(
                    workflow["state"]["merge_receipt"]["merge_commit"] == json!(CANDIDATE_COMMIT),
                    "the merge receipt does not name the candidate",
                )
            },
        )
        .then(
            "the workflow escalates without entering merging",
            |w: &mut World, _| {
                ensure(
                    w.verify_error.is_none(),
                    format!("unexpected tick error: {:?}", w.verify_error),
                )?;
                let workflow = w.workflow();
                let reason = workflow["state"]["escalation_reason"]
                    .as_str()
                    .unwrap_or_default();
                ensure(
                    workflow["phase"] == json!("escalated")
                        && workflow["enabled"] == json!(false)
                        && reason.contains("Workflow input could not be verified"),
                    format!(
                        "expected unbound verification escalation, got phase={} reason={reason}",
                        workflow["phase"]
                    ),
                )?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let merge_actions = db
                    .actions
                    .values()
                    .filter(|row| row["kind"] == json!("merge"))
                    .count();
                ensure(
                    merge_actions == 0,
                    format!("expected 0 merge actions, saw {merge_actions}"),
                )
            },
        )
        .then(
            "the workflow escalates without admitting a repair task",
            |w: &mut World, _| {
                ensure(
                    w.verify_error.is_none(),
                    format!("unexpected verify tick error: {:?}", w.verify_error),
                )?;
                let workflow = w.workflow();
                let reason = workflow["state"]["escalation_reason"]
                    .as_str()
                    .unwrap_or_default();
                ensure(
                    workflow["phase"] == json!("escalated")
                        && workflow["enabled"] == json!(false)
                        && reason.contains("without confirmed process cleanup"),
                    format!(
                        "expected escalated workflow, got phase={} reason={reason}",
                        workflow["phase"]
                    ),
                )?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let implement_tasks = db
                    .tasks
                    .values()
                    .filter(|row| row["mode"] == json!("implement"))
                    .count();
                ensure(
                    implement_tasks == 1,
                    format!("expected only the initial implement task, saw {implement_tasks}"),
                )?;
                let cancel_actions = db
                    .actions
                    .values()
                    .filter(|row| row["kind"] == json!("cancel"))
                    .count();
                ensure(
                    cancel_actions == 1,
                    format!("expected cleanup cancel action, saw {cancel_actions}"),
                )
            },
        )
}

#[test]
fn saga_external_phases_feature() {
    let report = verify(
        include_str!("../features/saga_external_phases.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_external_phases.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 5);
}

// Keep the canonical helper referenced for future scenarios.
#[allow(dead_code)]
fn _canonical(value: &Value) -> String {
    canonical_json(value)
}
