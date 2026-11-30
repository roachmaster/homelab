//! Database-free pinpoint regression tests for lived incidents I-1(a) and I-2
//! following `.agents/skills/pinpoint-scenarios/SKILL.md`:
//! - Given: production-reachable post-setup state declared directly in SagaDb
//! - When: single stimulus (recover_tx or ExternalWorkflowStore::run_once)
//! - Then: transition-only assertions over workflow, tasks, artifacts, and events.

#[allow(dead_code, unused_variables)]
#[path = "saga_harness.rs"]
mod saga_harness;

use forge_work::canonical::sha256_hex;
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::sha256_canonical;
use forge_work::external_workflow::{ExternalProfileInfo, ExternalWorkflowStore};
use forge_work::flow_config::{
    ExternalWorkflowPolicy, NativePolicyRef, RecipeCatalog, ResolvedRecipe, EXTERNAL_POLICY_ID,
};
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_error::WorkError;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{CoordinatorConfig, WorkflowDecisionPort, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use forge_work::workflow_tx::WorkflowTxFactory;
use saga_harness::{shared_db, ExternalSagaTxFactory, SagaTxFactory, SharedDb};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

const OWNER: &str = "incident-pinpoint";
const PROJECT: &str = "homelab";
const BASE_REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NATIVE_AUTHOR: &str = "codex-author";
const NATIVE_REVIEWER: &str = "codex-reviewer";
const NATIVE_POLICY_DIGEST: &str =
    "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523";
const EXT_AUTHOR: &str = "muse-db-primary";
const EXT_REVIEWER: &str = "codex-reviewer";

fn native_matcher(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

struct NativeCatalog {
    profiles: Vec<(String, CatalogProfile)>,
}

impl NativeCatalog {
    fn new() -> Self {
        Self {
            profiles: vec![
                (
                    NATIVE_AUTHOR.to_string(),
                    CatalogProfile {
                        execution_enabled: true,
                        backend: "codex".to_string(),
                        model: "gpt-5".to_string(),
                        backup_models: Vec::new(),
                        quota_handoff_profile: None,
                    },
                ),
                (
                    NATIVE_REVIEWER.to_string(),
                    CatalogProfile {
                        execution_enabled: true,
                        backend: "codex".to_string(),
                        model: "gpt-5".to_string(),
                        backup_models: Vec::new(),
                        quota_handoff_profile: None,
                    },
                ),
            ],
        }
    }
}

impl WorkflowCatalog for NativeCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        self.profiles
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, p)| p.clone())
    }

    fn resolve(
        &self,
        alias: &str,
        mode: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        self.profile(alias)?;
        let doc = json!({
            "version": 2,
            "backend": "codex",
            "model": "gpt-5",
            "resource_profile": "forge-coding-v10",
            "mode": mode,
            "generation_token_limit": Value::Null,
            "policy_digest": NATIVE_POLICY_DIGEST,
        });
        let digest = sha256_canonical(&doc);
        PinnedRecipe::parse(&doc, &digest, native_matcher).ok()
    }

    fn resolve_backup(
        &self,
        alias: &str,
        mode: &str,
        model: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        self.profile(alias)?;
        let doc = json!({
            "version": 2,
            "backend": "codex",
            "model": model,
            "resource_profile": "forge-coding-v10",
            "mode": mode,
            "generation_token_limit": Value::Null,
            "policy_digest": NATIVE_POLICY_DIGEST,
        });
        let digest = sha256_canonical(&doc);
        PinnedRecipe::parse(&doc, &digest, native_matcher).ok()
    }
}

struct PinpointDecisions;

impl WorkflowDecisionPort for PinpointDecisions {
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

fn native_workflow_store(db: &SharedDb) -> (WorkflowStore, Value) {
    let catalog = NativeCatalog::new();
    let policy = ProjectWorkflowPolicy::new(NATIVE_AUTHOR, NATIVE_REVIEWER, 3, false)
        .expect("valid project policy");
    let config = CoordinatorConfig {
        owner: OWNER.to_string(),
        allowed_projects: vec![PROJECT.to_string()],
        allowed_modes: vec!["plan".into(), "review".into(), "implement".into()],
        max_pending: 32,
        profiles: catalog.profiles.clone(),
        project_workflows: vec![(PROJECT.to_string(), policy.clone())],
        repair_policy: json!({}),
        workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
    };
    let snapshot = policy
        .snapshot(&catalog, &config.repair_policy, &native_matcher)
        .expect("policy snapshot");
    let store = WorkflowStore::new(
        config,
        Box::new(catalog),
        Box::new(SagaTxFactory { db: db.clone() }),
        Box::new(PinpointDecisions),
        Box::new(native_matcher),
        true,
    );
    (store, snapshot)
}

struct ExtCatalog;

impl RecipeCatalog for ExtCatalog {
    fn resolve(&self, profile: &str, mode: &str) -> Result<ResolvedRecipe, String> {
        if profile == EXT_REVIEWER {
            Ok(ResolvedRecipe {
                resource_profile: "forge-coding-v10".to_string(),
                policy_digest: NATIVE_POLICY_DIGEST.to_string(),
                backend: "codex".to_string(),
                document: json!({"backend": "codex", "mode": mode, "model": "gpt-5"}),
                digest: format!("reviewer-{mode}"),
            })
        } else {
            Ok(ResolvedRecipe {
                resource_profile: EXTERNAL_POLICY_ID.to_string(),
                policy_digest: "author-policy".to_string(),
                backend: "external-db".to_string(),
                document: json!({"backend": "external-db", "mode": mode, "model": "external-runner"}),
                digest: format!("author-{mode}"),
            })
        }
    }
}

fn external_workflow_store(db: &SharedDb) -> ExternalWorkflowStore {
    let policy = ExternalWorkflowPolicy::new(
        EXT_AUTHOR,
        EXT_REVIEWER,
        3,
        3,
        true,
        "merge",
        "forge-external-autonomy-v1",
    )
    .expect("valid external policy");
    let mut policies = BTreeMap::new();
    policies.insert(PROJECT.to_string(), policy);
    let mut profiles = BTreeMap::new();
    profiles.insert(
        EXT_AUTHOR.to_string(),
        ExternalProfileInfo {
            execution_enabled: true,
            branch: Some("feature/muse".to_string()),
        },
    );
    profiles.insert(
        EXT_REVIEWER.to_string(),
        ExternalProfileInfo {
            execution_enabled: true,
            branch: None,
        },
    );
    ExternalWorkflowStore::new(
        OWNER.to_string(),
        policies,
        Arc::new(ExtCatalog),
        NativePolicyRef {
            policy_id: "forge-coding-v10".to_string(),
            policy_digest: NATIVE_POLICY_DIGEST.to_string(),
        },
        Arc::new(ExternalSagaTxFactory { db: db.clone() }),
        profiles,
        "content-v2".to_string(),
        true,
        None,
        None,
        None,
    )
}

#[test]
fn i1a_coordinator_escalation_on_needs_reconcile_preserves_plan_artifact() {
    let db = shared_db();
    let (store, snapshot) = native_workflow_store(&db);
    let workflow_id = Uuid::from_u128(1001);
    let root_task_id = Uuid::from_u128(1002);
    let attempt1_id = Uuid::from_u128(1003);
    let attempt2_id = Uuid::from_u128(1004);
    let plan_text = "Prior approved plan artifact";
    let plan_sha = sha256_hex(plan_text.as_bytes());

    // Given: active native workflow whose root task already entered needs_reconcile
    // after a worker stop("scope_stopped"), with attempt #1's published plan intact.
    {
        let mut guard = db.lock().unwrap();
        guard.workflows.insert(
            workflow_id.to_string(),
            json!({
                "workflow_id": workflow_id.to_string(),
                "id": workflow_id.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "root_task_id": root_task_id.to_string(),
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
                "phase": "plan",
                "plan_revisions": 0,
                "escalation_reason": "",
                "enabled": true,
            }),
        );
        guard.tasks.insert(
            root_task_id.to_string(),
            json!({
                "id": root_task_id.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "workflow_id": workflow_id.to_string(),
                "workflow_required": true,
                "mode": "plan",
                "agent_profile": NATIVE_AUTHOR,
                "status": "needs_reconcile",
                "revision": 4,
                "latest_attempt_id": attempt2_id.to_string(),
                "base_revision": BASE_REV,
                "created_at": "2026-11-29T00:00:00+00:00",
            }),
        );
        guard.attempts.insert(
            attempt1_id.to_string(),
            json!({
                "attempt_id": attempt1_id.to_string(),
                "task_id": root_task_id.to_string(),
                "project_alias": PROJECT,
                "attempt_no": 1,
                "phase": "stopped",
                "outcome": "awaiting_review",
                "result_sha256": plan_sha,
                "content": plan_text,
                "reservation_active": false,
            }),
        );
        guard.attempts.insert(
            attempt2_id.to_string(),
            json!({
                "attempt_id": attempt2_id.to_string(),
                "task_id": root_task_id.to_string(),
                "project_alias": PROJECT,
                "attempt_no": 2,
                "phase": "stopped",
                "reservation_active": false,
            }),
        );
        guard.events.push(json!({
            "task_id": root_task_id.to_string(),
            "project_alias": PROJECT,
            "sequence": 4,
            "kind": "needs_reconcile",
            "payload": {
                "attempt_id": attempt2_id.to_string(),
                "reason": "stopped_without_publication",
                "cause": "scope_stopped",
                "actor": {"kind": "worker", "id": "incident-worker"},
            },
        }));
    }

    // When: one coordinator recover_tx tick runs.
    let factory = SagaTxFactory { db: db.clone() };
    factory
        .run(false, &mut |tx| {
            store.recover_tx(tx)?;
            Ok(Value::Null)
        })
        .unwrap();

    // Then: workflow escalates with reason recorded, plan artifact stays intact,
    // and no completed event is emitted.
    let guard = db.lock().unwrap();
    let wf = &guard.workflows[&workflow_id.to_string()];
    assert_eq!(wf["phase"], "escalated");
    assert_eq!(wf["enabled"], false);
    assert_eq!(wf["escalation_reason"], "Agent stopped: needs_reconcile");
    let attempt1 = &guard.attempts[&attempt1_id.to_string()];
    assert_eq!(attempt1["content"], plan_text);
    assert_eq!(attempt1["result_sha256"], plan_sha);
    assert!(!guard
        .event_kinds(root_task_id)
        .iter()
        .any(|k| k == "completed"));
}

#[test]
fn i2a_external_gen3_failed_task_cascades_across_11_queued_siblings() {
    let db = shared_db();
    let store = external_workflow_store(&db);
    let workflow_id = Uuid::from_u128(2001);
    let root_task_id = Uuid::from_u128(2002);
    let assignment_id = Uuid::from_u128(2003);
    let sibling_ids: Vec<Uuid> = (0..11).map(|i| Uuid::from_u128(2100 + i)).collect();

    // Given: active external workflow whose claimed task already failed on gen-3
    // release(), with 11 open siblings queued in the same workflow.
    {
        let mut guard = db.lock().unwrap();
        guard.workflows.insert(
            workflow_id.to_string(),
            json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "root_task_id": root_task_id.to_string(),
                "active_task_id": root_task_id.to_string(),
                "author_profile": EXT_AUTHOR,
                "reviewer_profile": EXT_REVIEWER,
                "policy_digest": "f".repeat(64),
                "snapshot": {"identity_protocol": "content-v2"},
                "phase": "plan",
                "revision": 1,
                "plan_revisions": 0,
                "code_revisions": 0,
                "enabled": true,
                "state": {},
                "lease_until": Value::Null,
                "updated_at": "2026-11-29T00:00:00+00:00",
            }),
        );
        guard.tasks.insert(
            root_task_id.to_string(),
            json!({
                "id": root_task_id.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "workflow_id": workflow_id.to_string(),
                "mode": "plan",
                "agent_profile": EXT_AUTHOR,
                "status": "failed",
                "revision": 7,
                "latest_attempt_id": Value::Null,
                "base_revision": BASE_REV,
                "correlation_id": root_task_id.to_string(),
            }),
        );
        guard.workflow_tasks.push(json!({
            "project_alias": PROJECT,
            "task_id": root_task_id.to_string(),
            "workflow_id": workflow_id.to_string(),
            "role": "root",
        }));
        guard.assignments.insert(
            assignment_id.to_string(),
            json!({
                "assignment_id": assignment_id.to_string(),
                "id": assignment_id.to_string(),
                "task_id": root_task_id.to_string(),
                "project_alias": PROJECT,
                "profile_alias": EXT_AUTHOR,
                "status": "failed",
                "generation": 3,
                "task_revision": 7,
            }),
        );
        guard.events.push(json!({
            "task_id": root_task_id.to_string(),
            "project_alias": PROJECT,
            "sequence": 7,
            "kind": "failed",
            "payload": {
                "provider": "muse-db",
                "assignment_id": assignment_id.to_string(),
                "generation": 3,
                "actor": {"kind": "agent", "id": EXT_AUTHOR},
            },
        }));
        for sib_id in &sibling_ids {
            guard.tasks.insert(
                sib_id.to_string(),
                json!({
                    "id": sib_id.to_string(),
                    "owner_id": OWNER,
                    "project_alias": PROJECT,
                    "workflow_id": workflow_id.to_string(),
                    "mode": "plan",
                    "agent_profile": EXT_AUTHOR,
                    "status": "queued",
                    "revision": 1,
                    "cancelled_at": Value::Null,
                    "latest_attempt_id": Value::Null,
                    "base_revision": BASE_REV,
                }),
            );
            guard.workflow_tasks.push(json!({
                "project_alias": PROJECT,
                "task_id": sib_id.to_string(),
                "workflow_id": workflow_id.to_string(),
                "role": "author",
            }));
        }
    }

    // When: one ExternalWorkflowStore::run_once step executes.
    let progressed = store.run_once().unwrap();
    assert!(progressed);

    // Then: workflow escalates, failed root task stays failed, all 11 queued siblings
    // transition to cancelled with cancelled_at set and cause = "workflow_cancelled".
    let guard = db.lock().unwrap();
    let wf = &guard.workflows[&workflow_id.to_string()];
    assert_eq!(wf["phase"], "escalated");
    assert_eq!(wf["enabled"], false);
    assert_eq!(guard.tasks[&root_task_id.to_string()]["status"], "failed");
    for sib_id in &sibling_ids {
        let sib = &guard.tasks[&sib_id.to_string()];
        assert_eq!(sib["status"], "cancelled");
        assert!(!sib["cancelled_at"].is_null());
        assert_eq!(sib["revision"], 2);

        let sib_events = guard.task_events(*sib_id);
        assert_eq!(sib_events.len(), 1);
        assert_eq!(sib_events[0]["kind"], "cancelled");
        assert_eq!(sib_events[0]["payload"]["cause"], "workflow_cancelled");
        assert_eq!(sib_events[0]["payload"]["actor"]["kind"], "coordinator");
    }
}

#[test]
fn i2b_external_gen1_released_task_does_not_cascade_siblings() {
    let db = shared_db();
    let store = external_workflow_store(&db);
    let workflow_id = Uuid::from_u128(3001);
    let root_task_id = Uuid::from_u128(3002);
    let assignment_id = Uuid::from_u128(3003);
    let sibling_ids: Vec<Uuid> = (0..11).map(|i| Uuid::from_u128(3100 + i)).collect();

    // Given: active external workflow after a generation-1 release() —
    // root task returned to status = "queued" (generation = 1 < 3, resumed event recorded),
    // and 11 queued siblings remain open.
    {
        let mut guard = db.lock().unwrap();
        guard.workflows.insert(
            workflow_id.to_string(),
            json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "root_task_id": root_task_id.to_string(),
                "active_task_id": root_task_id.to_string(),
                "author_profile": EXT_AUTHOR,
                "reviewer_profile": EXT_REVIEWER,
                "policy_digest": "f".repeat(64),
                "snapshot": {"identity_protocol": "content-v2"},
                "phase": "plan",
                "revision": 1,
                "plan_revisions": 0,
                "code_revisions": 0,
                "enabled": true,
                "state": {},
                "lease_until": Value::Null,
                "updated_at": "2026-11-29T00:00:00+00:00",
            }),
        );
        guard.tasks.insert(
            root_task_id.to_string(),
            json!({
                "id": root_task_id.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "workflow_id": workflow_id.to_string(),
                "mode": "plan",
                "agent_profile": EXT_AUTHOR,
                "status": "queued",
                "revision": 3,
                "latest_attempt_id": Value::Null,
                "base_revision": BASE_REV,
                "correlation_id": root_task_id.to_string(),
            }),
        );
        guard.workflow_tasks.push(json!({
            "project_alias": PROJECT,
            "task_id": root_task_id.to_string(),
            "workflow_id": workflow_id.to_string(),
            "role": "root",
        }));
        guard.assignments.insert(
            assignment_id.to_string(),
            json!({
                "assignment_id": assignment_id.to_string(),
                "id": assignment_id.to_string(),
                "task_id": root_task_id.to_string(),
                "project_alias": PROJECT,
                "profile_alias": EXT_AUTHOR,
                "status": "queued",
                "generation": 1,
                "task_revision": 3,
            }),
        );
        guard.events.push(json!({
            "task_id": root_task_id.to_string(),
            "project_alias": PROJECT,
            "sequence": 3,
            "kind": "resumed",
            "payload": {
                "provider": "muse-db",
                "assignment_id": assignment_id.to_string(),
                "generation": 1,
                "actor": {"kind": "agent", "id": EXT_AUTHOR},
            },
        }));
        for sib_id in &sibling_ids {
            guard.tasks.insert(
                sib_id.to_string(),
                json!({
                    "id": sib_id.to_string(),
                    "owner_id": OWNER,
                    "project_alias": PROJECT,
                    "workflow_id": workflow_id.to_string(),
                    "mode": "plan",
                    "agent_profile": EXT_AUTHOR,
                    "status": "queued",
                    "revision": 1,
                    "cancelled_at": Value::Null,
                    "latest_attempt_id": Value::Null,
                    "base_revision": BASE_REV,
                }),
            );
            guard.workflow_tasks.push(json!({
                "project_alias": PROJECT,
                "task_id": sib_id.to_string(),
                "workflow_id": workflow_id.to_string(),
                "role": "author",
            }));
        }
    }

    // When: one ExternalWorkflowStore::run_once step executes.
    let progressed = store.run_once().unwrap();
    assert!(!progressed);

    // Then: workflow remains active in phase = "plan", and all 11 siblings remain queued
    // with zero workflow_cancelled cancellations.
    let guard = db.lock().unwrap();
    let wf = &guard.workflows[&workflow_id.to_string()];
    assert_eq!(wf["phase"], "plan");
    assert_eq!(wf["enabled"], true);
    assert_eq!(guard.tasks[&root_task_id.to_string()]["status"], "queued");
    for sib_id in &sibling_ids {
        let sib = &guard.tasks[&sib_id.to_string()];
        assert_eq!(sib["status"], "queued");
        assert!(sib["cancelled_at"].is_null());
        assert!(guard.task_events(*sib_id).is_empty());
    }
}

#[test]
fn i2c_native_recover_tx_failed_task_cascades_across_11_queued_siblings() {
    let db = shared_db();
    let (store, snapshot) = native_workflow_store(&db);
    let workflow_id = Uuid::from_u128(4001);
    let root_task_id = Uuid::from_u128(4002);
    let sibling_ids: Vec<Uuid> = (0..11).map(|i| Uuid::from_u128(4100 + i)).collect();

    // Given: active native workflow with a failed root task and 11 queued sibling tasks.
    {
        let mut guard = db.lock().unwrap();
        guard.workflows.insert(
            workflow_id.to_string(),
            json!({
                "workflow_id": workflow_id.to_string(),
                "id": workflow_id.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "root_task_id": root_task_id.to_string(),
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
                "phase": "plan",
                "plan_revisions": 0,
                "escalation_reason": "",
                "enabled": true,
            }),
        );
        guard.tasks.insert(
            root_task_id.to_string(),
            json!({
                "id": root_task_id.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "workflow_id": workflow_id.to_string(),
                "workflow_required": true,
                "mode": "plan",
                "agent_profile": NATIVE_AUTHOR,
                "status": "failed",
                "revision": 2,
                "cancelled_at": Value::Null,
                "base_revision": BASE_REV,
                "created_at": "2026-11-29T00:00:00+00:00",
            }),
        );
        for (idx, sib_id) in sibling_ids.iter().enumerate() {
            guard.tasks.insert(
                sib_id.to_string(),
                json!({
                    "id": sib_id.to_string(),
                    "owner_id": OWNER,
                    "project_alias": PROJECT,
                    "workflow_id": workflow_id.to_string(),
                    "workflow_required": true,
                    "mode": "plan",
                    "agent_profile": NATIVE_AUTHOR,
                    "status": "queued",
                    "revision": 1,
                    "cancelled_at": Value::Null,
                    "base_revision": BASE_REV,
                    "created_at": format!("2026-11-29T00:01:{idx:02}+00:00"),
                }),
            );
        }
    }

    // When: one WorkflowStore::recover_tx tick runs.
    let factory = SagaTxFactory { db: db.clone() };
    factory
        .run(false, &mut |tx| {
            store.recover_tx(tx)?;
            Ok(Value::Null)
        })
        .unwrap();

    // Then: workflow escalates with "Agent stopped: failed", root task stays failed,
    // and escalate_workflow_tasks cancels all 11 siblings with cause = "workflow_cancelled".
    let guard = db.lock().unwrap();
    let wf = &guard.workflows[&workflow_id.to_string()];
    assert_eq!(wf["phase"], "escalated");
    assert_eq!(wf["enabled"], false);
    assert_eq!(wf["escalation_reason"], "Agent stopped: failed");
    assert_eq!(guard.tasks[&root_task_id.to_string()]["status"], "failed");
    for sib_id in &sibling_ids {
        let sib = &guard.tasks[&sib_id.to_string()];
        assert_eq!(sib["status"], "cancelled");
        assert!(!sib["cancelled_at"].is_null());
        assert_eq!(sib["revision"], 2);

        let sib_events = guard.task_events(*sib_id);
        assert_eq!(sib_events.len(), 1);
        assert_eq!(sib_events[0]["kind"], "cancelled");
        assert_eq!(sib_events[0]["payload"]["cause"], "workflow_cancelled");
        assert_eq!(sib_events[0]["payload"]["actor"]["kind"], "coordinator");
    }
}
