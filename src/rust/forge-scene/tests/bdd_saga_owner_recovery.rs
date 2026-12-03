//! Bindings for features/saga_owner_recovery.feature.
//! Two halves over the shared saga store
//! (tests/saga_harness.rs): the native coordinator leaves a
//! permission-blocked task alone (no automatic retry), and
//! the external store's approve-plan override flips an
//! exhausted, escalated workflow into implementation with
//! the owner recorded as the actor.

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::canonical::sha256_hex;
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::sha256_canonical;
use forge_work::external_grants::{EvidenceLock, ExternalGrantProvider};
use forge_work::external_workflow::{ExternalProfileInfo, ExternalWorkflowStore};
use forge_work::flow_config::{
    ExternalWorkflowPolicy, NativePolicyRef, RecipeCatalog, ResolvedRecipe, EXTERNAL_POLICY_ID,
};
use forge_work::operator_dtos::ExternalPlanApproveOverride;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_error::WorkError;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{CoordinatorConfig, WorkflowDecisionPort, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

#[path = "saga_harness.rs"]
mod saga_harness;
use saga_harness::{shared_db, ExternalSagaTxFactory, SagaTxFactory, SharedDb};

const PROJECT: &str = "homelab";
const AUTHOR: &str = "muse-db-primary";
const REVIEWER: &str = "codex-reviewer";
const NATIVE_DIGEST: &str = "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523";
const OWNER: &str = "saga-harness";

// ---------- native half (permission block) ----------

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
        "policy_digest": NATIVE_DIGEST,
    })
}

fn native_snapshot() -> Value {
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

fn native_workflow_id() -> Uuid {
    Uuid::from_u128(701)
}
fn blocked_task_id() -> Uuid {
    Uuid::from_u128(702)
}

// ---------- external half (approve override) ----------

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

/// The grant double: the grant row exists, and the retained
/// evidence shows no exhausted planning event and no
/// planning retry event (the legacy budget branch).
struct SagaGrants;

struct SagaEvidence;

impl EvidenceLock for SagaEvidence {
    fn lock_review_evidence(
        &mut self,
        _review_id: Uuid,
        _attempt_id: Uuid,
    ) -> Result<(), WorkError> {
        Ok(())
    }
    fn exhausted_reviewer_event(
        &mut self,
        _review_id: Uuid,
        _task_id: Uuid,
        _attempt_id: Uuid,
        _target_sha256: &str,
        _failure_status: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(None)
    }
    fn exhausted_planning_event(
        &mut self,
        _review_id: Uuid,
        _evidence_digest: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(None)
    }
    fn has_planning_retry_event(&mut self) -> Result<bool, WorkError> {
        Ok(false)
    }
}

impl ExternalGrantProvider for SagaGrants {
    fn acquire(
        &self,
        _owner: &str,
        _project: &str,
        _reviewer_profile: &str,
        _workflow_id: Uuid,
    ) -> Result<Box<dyn EvidenceLock>, WorkError> {
        Ok(Box::new(SagaEvidence))
    }
}

fn external_store(db: &SharedDb) -> ExternalWorkflowStore {
    external_store_with_grants(db, false, None)
}

fn external_store_with_grants(
    db: &SharedDb,
    retry_events: bool,
    grants: Option<Arc<dyn ExternalGrantProvider>>,
) -> ExternalWorkflowStore {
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
        OWNER.to_string(),
        policies,
        Arc::new(SagaCatalog),
        NativePolicyRef {
            policy_id: "forge-coding-v10".to_string(),
            policy_digest: NATIVE_DIGEST.to_string(),
        },
        Arc::new(ExternalSagaTxFactory { db: db.clone() }),
        profiles,
        "content-v2".to_string(),
        retry_events,
        grants,
        Some(Arc::new(SagaGrants)),
        None,
    )
}

fn ext_workflow_id() -> Uuid {
    Uuid::from_u128(801)
}
fn root_task_id() -> Uuid {
    Uuid::from_u128(802)
}
fn critic_task_id() -> Uuid {
    Uuid::from_u128(803)
}
fn review_id() -> Uuid {
    Uuid::from_u128(804)
}
fn plan_assignment_id() -> Uuid {
    Uuid::from_u128(805)
}
fn critic_attempt_id() -> Uuid {
    Uuid::from_u128(806)
}
fn receipt_id() -> Uuid {
    Uuid::from_u128(807)
}

const PLAN_CONTENT: &str = "The stranded plan document.";

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    override_receipt: Option<Value>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("the saga store is seeded")
    }

    fn seed_blocked(&self) {
        let snapshot = native_snapshot();
        let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_implement", &native_matcher)
            .expect("the implement recipe resolves");
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows.insert(
            native_workflow_id().to_string(),
            json!({
                "id": native_workflow_id().to_string(),
                "workflow_id": native_workflow_id().to_string(),
                "owner_id": "owner",
                "project_alias": PROJECT,
                "root_task_id": blocked_task_id().to_string(),
                "phase": "implement",
                "enabled": true,
                "escalation_reason": "",
                "plan_revisions": 0,
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
            }),
        );
        db.tasks.insert(
            blocked_task_id().to_string(),
            json!({
                "id": blocked_task_id().to_string(),
                "workflow_id": native_workflow_id().to_string(),
                "root_task_id": blocked_task_id().to_string(),
                "project_alias": PROJECT,
                "mode": "implement",
                "status": "blocked_permission",
                "revision": 2,
                "agent_profile": "agy-author",
                "pinned_recipe": recipe.to_dict(),
                "recipe_digest": recipe.digest,
                "created_at": "2026-11-27T00:00:00+00:00",
                "workflow_required": true,
            }),
        );
        db.events.push(json!({
            "project_alias": PROJECT,
            "task_id": blocked_task_id().to_string(),
            "kind": "blocked_permission",
            "payload": {"reason": "The agent was denied access to the repository."},
        }));
    }

    fn native_store(&self) -> WorkflowStore {
        self.native_store_with_repair_policy(json!({}))
    }

    fn native_store_with_repair_policy(&self, repair_policy: Value) -> WorkflowStore {
        self.native_store_with_retry_events(repair_policy, false)
    }

    fn native_store_with_retry_events(
        &self,
        repair_policy: Value,
        retry_events: bool,
    ) -> WorkflowStore {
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
            allowed_projects: vec![PROJECT.to_string()],
            allowed_modes: vec![
                "plan".to_string(),
                "review".to_string(),
                "implement".to_string(),
            ],
            max_pending: 8,
            profiles: profiles.clone(),
            project_workflows: vec![(
                PROJECT.to_string(),
                ProjectWorkflowPolicy::new("agy-author", "codex-reviewer", 3, false)
                    .expect("the project policy is valid"),
            )],
            repair_policy,
            workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
        };
        WorkflowStore::new(
            config,
            Box::new(ResolvingCatalog { profiles }),
            Box::new(SagaTxFactory { db: self.db() }),
            Box::new(SagaDecisions),
            Box::new(native_matcher),
            retry_events,
        )
    }

    fn seed_exhausted(&self) {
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
        let native_ref = NativePolicyRef {
            policy_id: "forge-coding-v10".to_string(),
            policy_digest: NATIVE_DIGEST.to_string(),
        };
        let snapshot = policy
            .snapshot(&SagaCatalog, &native_ref)
            .expect("the policy snapshot resolves");
        let plan_sha = sha256_hex(PLAN_CONTENT.as_bytes());
        // The immutable review target for the stranded plan.
        let target = json!({
            "version": 1,
            "kind": "external_database_review",
            "workflow_id": ext_workflow_id().to_string(),
            "review_id": review_id().to_string(),
            "reviewer_task_id": critic_task_id().to_string(),
            "reviewer_profile": REVIEWER,
            "target_kind": "plan",
            "source_task_id": root_task_id().to_string(),
            "source_assignment_id": plan_assignment_id().to_string(),
            "source_sha256": plan_sha,
            "source_revision": 2,
            "source_base_revision": "b".repeat(40),
            "review_base_revision": "b".repeat(40),
            "request_prompt": "Plan the stranded work.",
            "acceptance_criteria": "A complete plan.",
            "source_content": PLAN_CONTENT,
            "approved_plan": Value::Null,
            "candidate": Value::Null,
            "required_attestations": [],
        });
        let target_raw = forge_work::canonical::canonical_json(&target);
        let target_sha = sha256_hex(target_raw.as_bytes());
        // The reviewer's revise verdict, exactly as the
        // native result carried it.
        let verdict = json!({
            "version": 1,
            "workflow_id": ext_workflow_id().to_string(),
            "review_id": review_id().to_string(),
            "reviewer_task_id": critic_task_id().to_string(),
            "source_assignment_id": plan_assignment_id().to_string(),
            "source_sha256": plan_sha,
            "context_sha256": target_sha,
            "target_kind": "plan",
            "decision": "revise",
            "summary": "The plan needs another round.",
            "findings": [{
                "finding_id": "F-1",
                "category": "scope",
                "summary": "The plan omits the migration step.",
                "status": "open",
            }],
            "attested_finding_ids": [],
        });
        let verdict_raw = serde_json::to_string(&verdict).expect("verdict serializes");
        let verdict_sha = sha256_hex(verdict_raw.as_bytes());
        let parsed_verdict =
            forge_work::external_review::parse_verdict(&verdict_raw, &target, &target_sha)
                .expect("the verdict parses against its target");
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows.insert(
            ext_workflow_id().to_string(),
            json!({
                "id": ext_workflow_id().to_string(),
                "workflow_id": ext_workflow_id().to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "root_task_id": root_task_id().to_string(),
                "active_task_id": root_task_id().to_string(),
                "author_profile": AUTHOR,
                "reviewer_profile": REVIEWER,
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
                "phase": "escalated",
                "enabled": false,
                "revision": 7,
                "plan_revisions": 3,
                "code_revisions": 0,
                "lease_token": Value::Null,
                "lease_until": Value::Null,
                "state": {
                    "base_revision": "b".repeat(40),
                    "escalation_reason": "The plan revision budget is exhausted. 3 of 3 revisions used.",
                    "active_review_id": review_id().to_string(),
                },
            }),
        );
        db.tasks.insert(
            root_task_id().to_string(),
            json!({
                "id": root_task_id().to_string(),
                "workflow_id": ext_workflow_id().to_string(),
                "project_alias": PROJECT,
                "mode": "plan",
                "status": "cancelled",
                "revision": 3,
                "latest_attempt_id": Value::Null,
                "cancelled_at": "2026-11-27T01:30:00+00:00",
                "agent_profile": AUTHOR,
                "pinned_recipe": {"backend": "external-db", "mode": "plan", "model": "external"},
                "recipe_digest": "author-plan",
                "prompt": "Plan the stranded work.",
                "acceptance_criteria": "A complete plan.",
                "base_revision": "b".repeat(40),
                "workflow_required": true,
            }),
        );
        db.tasks.insert(
            critic_task_id().to_string(),
            json!({
                "id": critic_task_id().to_string(),
                "workflow_id": ext_workflow_id().to_string(),
                "project_alias": PROJECT,
                "mode": "review",
                "status": "completed",
                "revision": 5,
                "latest_attempt_id": critic_attempt_id().to_string(),
                "agent_profile": REVIEWER,
                "pinned_recipe": {"backend": "codex", "mode": "review", "model": "codex-primary"},
                "recipe_digest": "reviewer-review",
                "workflow_required": true,
            }),
        );
        for (task, role) in [(root_task_id(), "root"), (critic_task_id(), "reviewer")] {
            db.workflow_tasks.push(json!({
                "project_alias": PROJECT,
                "task_id": task.to_string(),
                "workflow_id": ext_workflow_id().to_string(),
                "role": role,
            }));
        }
        db.attempts.insert(
            critic_attempt_id().to_string(),
            json!({
                "id": critic_attempt_id().to_string(),
                "attempt_id": critic_attempt_id().to_string(),
                "task_id": critic_task_id().to_string(),
                "task_revision": 4,
                "unit_name": "forge-attempt-critic.service",
                "result_byte_count": verdict_raw.len(),
                "result_chunk_count": 1,
                "result_sha256": verdict_sha,
                "receipt_id": receipt_id().to_string(),
                "chunks": [verdict_raw],
                "phase": "finished",
            }),
        );
        db.receipts.insert(
            receipt_id().to_string(),
            json!({
                "id": receipt_id().to_string(),
                "task_id": critic_task_id().to_string(),
                "attempt_id": critic_attempt_id().to_string(),
                "task_revision": 4,
                "stop_proof": {
                    "scope_stopped": true,
                    "source": "systemd",
                    "unit_name": "forge-attempt-critic.service",
                    "checked_at": "2026-11-27T01:05:00+00:00",
                },
            }),
        );
        db.reviews.insert(
            review_id().to_string(),
            json!({
                "id": review_id().to_string(),
                "review_id": review_id().to_string(),
                "workflow_id": ext_workflow_id().to_string(),
                "target_kind": "plan",
                "status": "revise",
                "source_task_id": root_task_id().to_string(),
                "source_assignment_id": plan_assignment_id().to_string(),
                "source_sha256": plan_sha,
                "reviewer_task_id": critic_task_id().to_string(),
                "reviewer_attempt_id": critic_attempt_id().to_string(),
                "reviewer_result_sha256": verdict_sha,
                "target_json": target_raw,
                "target_sha256": target_sha,
                "verdict": parsed_verdict,
                "receipt": {
                    "review_id": review_id().to_string(),
                    "reviewer_task_id": critic_task_id().to_string(),
                    "reviewer_attempt_id": critic_attempt_id().to_string(),
                    "reviewer_result_sha256": verdict_sha,
                    "reconciliation_receipt_id": receipt_id().to_string(),
                    "context_sha256": target_sha,
                    "source_sha256": plan_sha,
                    "decision": "revise",
                },
                "updated_at": "2026-11-27T01:00:00+00:00",
            }),
        );
        db.ext_artifacts.insert(
            root_task_id().to_string(),
            json!({
                "assignment_id": plan_assignment_id().to_string(),
                "sha256": plan_sha,
                "content": PLAN_CONTENT,
            }),
        );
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
            "the store can hold a permission-blocked task with its block recorded",
            |w: &mut World, _| {
                w.seed_blocked();
                Ok(())
            },
        )
        .given(
            "a workflow can be escalated after its plan revisions are exhausted",
            |w: &mut World, _| {
                w.seed_exhausted();
                Ok(())
            },
        )
        .when("the coordinator ticks", |w: &mut World, _| {
            let store = w.native_store();
            let _ = store
                .claim("saga-coordinator")
                .map_err(|error| error.to_string())?;
            Ok(())
        })
        .when(
            "the owner approves the workflow by override",
            |w: &mut World, _| {
                let store = external_store(&w.db());
                let command = ExternalPlanApproveOverride::new(
                    PROJECT,
                    ext_workflow_id(),
                    root_task_id(),
                    review_id(),
                    plan_assignment_id(),
                    &sha256_hex(PLAN_CONTENT.as_bytes()),
                    7,
                    3,
                    "override-key-1",
                    "The owner accepts the plan as-is.",
                    "acceptance:owner-review",
                    true,
                )
                .map_err(|error| error.to_string())?;
                w.override_receipt = Some(
                    store
                        .approve_plan_override(&command)
                        .map_err(|error| error.to_string())?,
                );
                Ok(())
            },
        )
        .then(
            "the task remains blocked on permission",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                ensure(
                    db.tasks[&blocked_task_id().to_string()]["status"]
                        == json!("blocked_permission"),
                    "the blocked task moved",
                )
            },
        )
        .then("no automatic retry is queued", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(
                db.tasks
                    .values()
                    .all(|row| row["status"] != json!("queued")),
                "a retry was queued",
            )?;
            ensure(db.actions.is_empty(), "a recovery action was recorded")
        })
        .then(
            "the override is recorded with the owner as its actor",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let row = db
                    .plan_overrides
                    .values()
                    .next()
                    .ok_or("no override audit row was recorded")?;
                ensure(
                    row["owner_id"] == json!(OWNER),
                    "the audit row does not name the owner",
                )?;
                let workflow = &db.workflows[&ext_workflow_id().to_string()];
                let actor = &workflow["state"]["plan_approve_override"]["actor"];
                ensure(
                    actor["id"] == json!(OWNER) || actor["name"] == json!(OWNER),
                    format!("the recorded actor was {actor}"),
                )
            },
        )
        .then(
            "the workflow proceeds to implementation",
            |w: &mut World, _| {
                let receipt = w.override_receipt.as_ref().ok_or("no override receipt")?;
                ensure(
                    receipt["status"] == json!("implement_queued")
                        && receipt["phase"] == json!("implement"),
                    format!("the receipt was {receipt}"),
                )?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let workflow = &db.workflows[&ext_workflow_id().to_string()];
                ensure(
                    workflow["enabled"] == json!(true)
                        && workflow["state"]["approved_plan"]["sha256"]
                            == json!(sha256_hex(PLAN_CONTENT.as_bytes())),
                    "the workflow does not carry the approved plan",
                )?;
                let implement = db.tasks.values().find(|row| {
                    row["mode"] == json!("implement")
                        && row["workflow_id"] == json!(ext_workflow_id().to_string())
                });
                ensure(implement.is_some(), "no implementation task was queued")
            },
        )
}

#[test]
fn saga_owner_recovery_feature() {
    let report = verify(
        include_str!("../features/saga_owner_recovery.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_owner_recovery.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}

#[path = "saga_owner_control/cases.rs"]
mod owner_control_cases;

#[path = "saga_owner_control/external_recovery.rs"]
mod external_recovery_cases;
