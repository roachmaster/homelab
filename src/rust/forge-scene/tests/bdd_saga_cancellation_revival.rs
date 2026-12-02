//! Bindings for features/saga_cancellation_revival.feature:
//! the external store's owner cancel and the native store's
//! workflow revival, both over the shared saga store
//! (tests/saga_harness.rs).

#[path = "saga_harness.rs"]
mod saga_harness;

use std::collections::BTreeMap;
use std::sync::Arc;

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::sha256_canonical;
use forge_work::external_tx::ExternalTxFactory;
use forge_work::external_workflow::{ExternalProfileInfo, ExternalWorkflowStore};
use forge_work::flow_config::{
    ExternalWorkflowPolicy, NativePolicyRef, RecipeCatalog, ResolvedRecipe, EXTERNAL_POLICY_ID,
};
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_error::WorkError;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{CoordinatorConfig, WorkflowDecisionPort, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use serde_json::{json, Value};
use uuid::Uuid;

use saga_harness::{shared_db, ExternalSagaTxFactory, SharedDb};

// ---------------------------------------------------------------------
// External half (owner cancel)
// ---------------------------------------------------------------------

const PROJECT: &str = "homelab";
const AUTHOR: &str = "muse-db-primary";
const REVIEWER: &str = "codex-reviewer";
const NATIVE_DIGEST: &str = "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523";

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

// ---------------------------------------------------------------------
// Native half (workflow revival)
// ---------------------------------------------------------------------

fn native_matcher(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

fn agy_recipe(mode: &str, model: &str) -> Value {
    json!({
        "version": 2,
        "backend": "antigravity",
        "model": model,
        "resource_profile": "forge-coding-v10",
        "mode": mode,
        "generation_token_limit": null,
        "policy_digest": "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523",
    })
}

fn snapshot() -> Value {
    let mut snapshot = json!({
        "author_profile": "agy-author",
        "reviewer_profile": "codex-reviewer",
        "recipes": {
            "author_plan": {"recipe": agy_recipe("plan", "gemini-primary"), "digest": "d-plan"},
            "author_implement": {"recipe": agy_recipe("implement", "gemini-primary"), "digest": "d-impl"},
            "reviewer_review": {"recipe": agy_recipe("review", "gemini-primary"), "digest": "d-rev"},
        },
    });
    let digest = sha256_canonical(&snapshot);
    snapshot["policy_digest"] = json!(digest);
    snapshot
}

struct ResolvingCatalog {
    profiles: Vec<(String, CatalogProfile)>,
}

impl WorkflowCatalog for ResolvingCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        self.profiles
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, profile)| profile.clone())
    }

    fn resolve(
        &self,
        _alias: &str,
        mode: &str,
        matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = agy_recipe(mode, "gemini-primary");
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, matcher).ok()
    }

    fn resolve_backup(
        &self,
        _alias: &str,
        mode: &str,
        model: &str,
        matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = agy_recipe(mode, model);
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, matcher).ok()
    }

    fn resolve_handoff(
        &self,
        alias: &str,
        mode: &str,
        matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<(String, PinnedRecipe)> {
        let recipe = agy_recipe(mode, "gemini-primary");
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, matcher)
            .ok()
            .map(|pinned| (alias.to_string(), pinned))
    }
}

struct SagaDecisions;

impl WorkflowDecisionPort for SagaDecisions {
    fn plan_decide(&self, _request: &PlanDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide(&self, _request: &ReviewDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume(&self, request: &ResumeRequest) -> Result<Value, WorkError> {
        Ok(json!({"status": "resumed", "task_id": request.task_id.to_string()}))
    }
    fn resume_corrected(
        &self,
        _request: &ResumeRequest,
        _authority: &forge_work::reviewer_correction::BoundReviewerCorrectionAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_native_retry(
        &self,
        _request: &ResumeRequest,
        _authority: &forge_work::workflow_ingress::BoundNativeRetryAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_plan_lineage(
        &self,
        _request: &ResumeRequest,
        _authority: &forge_work::plan_lineage::BoundPlanLineageAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_preparation(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &forge_work::workflow_ingress::BoundPreparationRetryAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_owner(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &forge_work::owner_reverification::BoundOwnerVerificationAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_postfix(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &forge_work::native_ci_postfix::BoundPostfixVerificationAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn handoff_author(
        &self,
        _command: &forge_work::operator_dtos::AuthorHandoff,
        _target_profile: &str,
        _recipe: &PinnedRecipe,
        _workspace_digest: Option<&str>,
        _authority: &forge_work::agent_handoff::BoundAuthorHandoffAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
}

fn native_store(db: &SharedDb) -> WorkflowStore {
    let profile = |model: &str| CatalogProfile {
        execution_enabled: true,
        backend: "antigravity".to_string(),
        model: model.to_string(),
        backup_models: Vec::new(),
        quota_handoff_profile: None,
    };
    let profiles = vec![
        ("agy-author".to_string(), profile("gemini-primary")),
        ("codex-reviewer".to_string(), profile("gemini-primary")),
    ];
    let config = CoordinatorConfig {
        owner: "owner".to_string(),
        allowed_projects: vec!["homelab".to_string()],
        allowed_modes: vec![
            "plan".to_string(),
            "review".to_string(),
            "implement".to_string(),
        ],
        max_pending: 8,
        profiles: profiles.clone(),
        project_workflows: vec![(
            "homelab".to_string(),
            ProjectWorkflowPolicy::new("agy-author", "codex-reviewer", 3, false)
                .expect("the project policy is valid"),
        )],
        repair_policy: json!({}),
        workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
    };
    WorkflowStore::new(
        config,
        Box::new(ResolvingCatalog { profiles }),
        Box::new(saga_harness::SagaTxFactory { db: db.clone() }),
        Box::new(SagaDecisions),
        Box::new(native_matcher),
        false,
    )
}

// ---------------------------------------------------------------------
// World
// ---------------------------------------------------------------------

fn workflow_id() -> Uuid {
    Uuid::from_u128(201)
}
fn root_task_id() -> Uuid {
    Uuid::from_u128(202)
}
fn plan_decision_id() -> Uuid {
    Uuid::from_u128(203)
}

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    task_id: Option<Uuid>,
    cancel: Option<Result<Option<Value>, WorkError>>,
    revive: Option<Result<Value, WorkError>>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("world assembled")
    }

    fn admit_external(&mut self) {
        let db = self.db();
        let task_id = Uuid::from_u128(301);
        self.task_id = Some(task_id);
        db.lock().unwrap_or_else(|p| p.into_inner()).tasks.insert(
            task_id.to_string(),
            json!({
                "id": task_id.to_string(),
                "project_alias": PROJECT,
                "agent_profile": AUTHOR,
                "mode": "plan",
                "status": "queued",
                "latest_attempt_id": Value::Null,
                "prompt": "Write the plan for the saga harness.",
                "acceptance_criteria": "The plan is complete.",
                "revision": 1,
            }),
        );
        let store = external_store(&db);
        let factory = ExternalSagaTxFactory { db: db.clone() };
        factory
            .run(false, &mut |tx| {
                store.admit(tx, PROJECT, task_id).map(|_| Value::Null)
            })
            .expect("admission succeeds");
    }

    fn cancel(&mut self, cause: Option<&str>) {
        let db = self.db();
        let store = external_store(&db);
        let actor = Actor::new(ActorKind::Operator, "owner");
        self.cancel = Some(store.cancel(
            PROJECT,
            self.task_id.expect("task admitted"),
            1,
            "cancel-key-1",
            Some(&actor),
            cause,
        ));
    }

    fn seed_escalated(&mut self) {
        let snapshot = snapshot();
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows.insert(
            workflow_id().to_string(),
            json!({
                "id": workflow_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "owner_id": "owner",
                "project_alias": "homelab",
                "root_task_id": root_task_id().to_string(),
                "phase": "escalated",
                "enabled": false,
                "escalation_reason": "Agent stopped: failed",
                "plan_revisions": 0,
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
            }),
        );
        db.tasks.insert(
            root_task_id().to_string(),
            json!({
                "id": root_task_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "root_task_id": root_task_id().to_string(),
                "project_alias": "homelab",
                "mode": "implement",
                "status": "cancelled",
                "revision": 3,
                "plan_decision_id": plan_decision_id().to_string(),
                "agent_profile": "agy-author",
                "prompt": "Implement the approved plan.",
                "base_revision": "base-1",
                "created_at": "2026-11-27T00:00:00+00:00",
                "workflow_required": true,
            }),
        );
        db.plan_decisions.insert(
            plan_decision_id().to_string(),
            json!({
                "id": plan_decision_id().to_string(),
                "decision_id": plan_decision_id().to_string(),
                "task_id": root_task_id().to_string(),
                "decision": "resume",
            }),
        );
    }

    fn revive(&mut self) {
        let db = self.db();
        let store = native_store(&db);
        self.revive = Some(store.revive_workflow(
            "homelab",
            workflow_id(),
            "revive-key-1",
            "Resume after the escalation.",
            None,
        ));
    }

    fn task_status(&self, task_id: Uuid) -> String {
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.tasks[&task_id.to_string()]["status"]
            .as_str()
            .unwrap_or("")
            .to_string()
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
            "the external workflow can admit a plan task for its author",
            |w: &mut World, _| {
                w.admit_external();
                Ok(())
            },
        )
        .given("the author's attempt can be live", |w: &mut World, _| {
            let db = w.db();
            let attempt_id = Uuid::from_u128(302);
            db.lock()
                .unwrap_or_else(|p| p.into_inner())
                .attempts
                .insert(
                    attempt_id.to_string(),
                    json!({
                        "id": attempt_id.to_string(),
                        "task_id": w.task_id.expect("task admitted").to_string(),
                        "status": "running",
                    }),
                );
            Ok(())
        })
        .given(
            "a workflow can be escalated and disabled with an approved plan",
            |w: &mut World, _| {
                w.seed_escalated();
                Ok(())
            },
        )
        .given(
            "a person can have cancelled work in the workflow",
            |w: &mut World, _| {
                let db = w.db();
                db.lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .events
                    .push(json!({
                        "task_id": root_task_id().to_string(),
                        "kind": "cancelled",
                        "actor_kind": "operator",
                        "actor_id": "owner",
                        "occurred_at": "2026-11-27T01:30:00+00:00",
                    }));
                Ok(())
            },
        )
        .when(
            "the owner cancels the task with a cause",
            |w: &mut World, _| {
                w.cancel(Some("operator_request"));
                Ok(())
            },
        )
        .when(
            "the owner cancels the task with an unknown cause",
            |w: &mut World, _| {
                w.cancel(Some("not-a-cause"));
                Ok(())
            },
        )
        .when("the owner revives the workflow", |w: &mut World, _| {
            w.revive();
            Ok(())
        })
        .then(
            "the cancellation receipt is recorded",
            |w: &mut World, _| {
                let result = w.cancel.as_ref().ok_or("no cancel result")?;
                match result {
                    Ok(Some(receipt)) => ensure(
                        receipt["status"] == json!("cancelled"),
                        format!("receipt was {receipt}"),
                    ),
                    other => Err(format!("the cancel did not record a receipt: {other:?}")),
                }?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                ensure(
                    db.control_receipts.len() == 1,
                    "the control receipt was not stored",
                )
            },
        )
        .then(
            "the event stream shows cancelled carrying the cause",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let task_id = w.task_id.expect("task admitted");
                ensure(
                    db.event_kinds(task_id).contains(&"cancelled".to_string()),
                    "no cancelled event was recorded",
                )?;
                ensure(
                    db.events.iter().any(|event| {
                        event["task_id"] == json!(task_id.to_string())
                            && event.to_string().contains("operator_request")
                    }),
                    "the cancelled event does not carry the cause",
                )
            },
        )
        .then("the task is terminal", |w: &mut World, _| {
            let status = w.task_status(w.task_id.expect("task admitted"));
            ensure(status == "cancelled", format!("task status was {status}"))
        })
        .then("the cancellation is rejected", |w: &mut World, _| {
            let result = w.cancel.as_ref().ok_or("no cancel result")?;
            match result {
                Err(WorkError::Rejected { code, .. }) => {
                    ensure(code == "invalid_request", format!("rejection was {code}"))
                }
                other => Err(format!("the cancel was not rejected: {other:?}")),
            }
        })
        .then("the task stays queued", |w: &mut World, _| {
            let status = w.task_status(w.task_id.expect("task admitted"));
            ensure(status == "queued", format!("task status was {status}"))
        })
        .then("the task is marked cancel requested", |w: &mut World, _| {
            let status = w.task_status(w.task_id.expect("task admitted"));
            ensure(
                status == "cancel_requested",
                format!("task status was {status}"),
            )
        })
        .then("the workflow phase is cancelled", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let phases: Vec<String> = db
                .workflows
                .values()
                .map(|row| row["phase"].as_str().unwrap_or("").to_string())
                .collect();
            ensure(
                phases.iter().any(|phase| phase == "cancelled"),
                "no workflow reached the cancelled phase",
            )
        })
        .then(
            "a superseding task is queued with a fresh identity",
            |w: &mut World, _| {
                let result = w.revive.as_ref().ok_or("no revive result")?;
                let receipt = match result {
                    Ok(receipt) => receipt.clone(),
                    Err(error) => return Err(format!("the revival failed: {error}")),
                };
                ensure(
                    receipt["status"] == json!("revived"),
                    format!("receipt was {receipt}"),
                )?;
                let new_task = receipt["task_id"]
                    .as_str()
                    .and_then(|raw| Uuid::parse_str(raw).ok())
                    .ok_or("the receipt names no new task")?;
                ensure(
                    new_task != root_task_id(),
                    "the revival reused the stopped task",
                )?;
                ensure(
                    w.task_status(new_task) == "queued",
                    "the superseding task is not queued",
                )
            },
        )
        .then(
            "the workflow is enabled in phase implement",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let workflow = &db.workflows[&workflow_id().to_string()];
                ensure(
                    workflow["phase"] == json!("implement") && workflow["enabled"] == json!(true),
                    "the workflow was not re-enabled in implement",
                )
            },
        )
        .then("the revival is recorded", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(
                db.actions.values().any(|row| {
                    row["source_key"]
                        .as_str()
                        .map(|key| key.contains("revive-key-1"))
                        .unwrap_or(false)
                        && row["finish_receipt"]["status"] == json!("workflow_revived")
                }),
                "the revival action was not recorded",
            )
        })
        .then(
            "the revival is refused as operator cancelled",
            |w: &mut World, _| {
                let result = w.revive.as_ref().ok_or("no revive result")?;
                match result {
                    Ok(receipt) => ensure(
                        receipt["status"] == json!("refused")
                            && receipt["reason"] == json!("operator_cancelled"),
                        format!("receipt was {receipt}"),
                    ),
                    Err(error) => Err(format!("the revival errored: {error}")),
                }
            },
        )
        .then("no superseding task is created", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(db.tasks.len() == 1, "a superseding task was created")
        })
}

#[test]
fn saga_cancellation_revival_feature() {
    let report = verify(
        include_str!("../features/saga_cancellation_revival.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_cancellation_revival.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 5);
}
