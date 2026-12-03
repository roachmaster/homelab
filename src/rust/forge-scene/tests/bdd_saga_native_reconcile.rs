//! Bindings for features/saga_native_reconcile.feature (Scenarios 5 & 6):
//! - Scenario 5: Deadline stop gated by REAL `SystemdSupervisor` stop proof:
//!   tick 1 has `ActiveState=active, MainPID=4242` + `populated 1` -> refuses
//!   stop proof, 0 receipts, 0 duplicate claims; tick 2 has `ActiveState=inactive,
//!   MainPID=0` + `populated 0` -> receipt persisted at exact `task_revision`,
//!   approved plan preserved, resumed once and completed to `awaiting_review`.
//! - Scenario 6A: Worker crash / lease expiry (`expire_leases`) -> `needs_reconcile`
//!   with `cause == "lease_lost"` + reconciliation receipt.
//! - Scenario 6B: Fatal `WorkerError::execution("failed", ...)` -> `failed` with
//!   `cause == "agent_failed"` -> `WorkflowStore::claim` resolves open retry events
//!   and sets workflow `phase == "escalated"`.

#[path = "saga_worker_harness.rs"]
mod saga_worker_harness;

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::sha256_canonical;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_actors::{Actor, ActorKind, Cause};
use forge_work::work_error::WorkError;
use forge_work::work_events::EventKind;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{CoordinatorConfig, WorkflowDecisionPort, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use forge_work_worker::ports_store::WorkerStorePort;
use forge_work_worker::types::CliOutcome;
use saga_worker_harness::saga_harness::{
    apply_resume_transition, lock_db, record_event, shared_db, SagaTxFactory, SharedDb,
};
use saga_worker_harness::{
    build_coding_worker, pinned_recipe_for, saga_worker_config, unstopped_proof, BuiltWorker,
    ManualClock, ProfileSpec, RunnerScript, SafeTempDir, SagaWorkerStore,
};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/saga_native_reconcile.feature");
const PROJECT: &str = "homelab";
const BASE_REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn native(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

struct ReconcileCatalog {
    policy_digest: String,
    profiles: Vec<(String, CatalogProfile)>,
}

impl WorkflowCatalog for ReconcileCatalog {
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
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = json!({
            "version": 2,
            "backend": "codex",
            "model": "gpt-5",
            "resource_profile": "forge-coding-v10",
            "mode": mode,
            "generation_token_limit": Value::Null,
            "policy_digest": self.policy_digest,
        });
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, native_matcher).ok()
    }

    fn resolve_backup(
        &self,
        alias: &str,
        mode: &str,
        _model: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        self.resolve(alias, mode, native_matcher)
    }

    fn resolve_handoff(
        &self,
        alias: &str,
        mode: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<(String, PinnedRecipe)> {
        self.resolve(alias, mode, native_matcher)
            .map(|p| (alias.to_string(), p))
    }
}

struct NoopDecisions;

impl WorkflowDecisionPort for NoopDecisions {
    fn plan_decide(&self, _request: &PlanDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide(&self, _request: &ReviewDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume(&self, _request: &ResumeRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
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

struct World {
    root: Option<SafeTempDir>,
    db: SharedDb,
    script: RunnerScript,
    worker: Option<BuiltWorker>,
    workflow_id: Uuid,
    task_id: Uuid,
    plan_decision_id: Uuid,
    retry_event_id: Uuid,
    correlation_id: String,
    active_unit: Option<String>,
    receipts_after_tick1: usize,
    claims_after_tick1: usize,
    tick2_receipt_revision: Option<i64>,
    tick2_expected_revision: Option<i64>,
    observed_plan_on_reexec: Option<Value>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            root: None,
            db: shared_db(),
            script: RunnerScript::new(),
            worker: None,
            workflow_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            plan_decision_id: Uuid::new_v4(),
            retry_event_id: Uuid::new_v4(),
            correlation_id: Uuid::new_v4().to_string(),
            active_unit: None,
            receipts_after_tick1: 0,
            claims_after_tick1: 0,
            tick2_receipt_revision: None,
            tick2_expected_revision: None,
            observed_plan_on_reexec: None,
        }
    }
}

impl World {
    fn assemble(&mut self) -> Result<(), String> {
        let root = SafeTempDir::new("saga-native-reconcile")?;
        let cfg = saga_worker_config(
            &root,
            "worker-reconcile-1",
            "forge-owner",
            PROJECT,
            &[ProfileSpec::codex_author(), ProfileSpec::codex_reviewer()],
        )?;
        let built = build_coding_worker(
            self.db.clone(),
            &root,
            cfg,
            PROJECT,
            BASE_REV,
            self.script.clone(),
            ManualClock::new(1_700_000_000.0),
        )?;
        self.worker = Some(built);
        self.root = Some(root);
        Ok(())
    }

    fn seed_implement_task(&self, with_plan: bool, with_open_retry: bool) -> Result<(), String> {
        let built = self.worker.as_ref().ok_or("worker missing")?;
        let plan_recipe = pinned_recipe_for(&built.config, "codex-author", None, "plan")?;
        let impl_recipe = pinned_recipe_for(&built.config, "codex-author", None, "implement")?;
        let rev_recipe = pinned_recipe_for(&built.config, "codex-reviewer", None, "review")?;
        let impl_digest = sha256_canonical(&impl_recipe);

        let mut snapshot = json!({
            "author_profile": "codex-author",
            "reviewer_profile": "codex-reviewer",
            "recipes": {
                "author_plan": {"recipe": plan_recipe, "digest": sha256_canonical(&plan_recipe)},
                "author_implement": {"recipe": impl_recipe, "digest": impl_digest},
                "reviewer_review": {"recipe": rev_recipe, "digest": sha256_canonical(&rev_recipe)},
            },
        });
        snapshot["policy_digest"] = json!(sha256_canonical(&snapshot));

        let mut db = lock_db(&self.db);
        db.main_head = Some(BASE_REV.to_string());
        db.workflows.insert(
            self.workflow_id.to_string(),
            json!({
                "id": self.workflow_id.to_string(),
                "workflow_id": self.workflow_id.to_string(),
                "owner_id": "forge-owner",
                "project_alias": PROJECT,
                "root_task_id": self.task_id.to_string(),
                "phase": "implement",
                "enabled": true,
                "escalation_reason": "",
                "plan_revisions": 0,
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
            }),
        );
        if with_plan {
            db.plan_decisions.insert(
                self.plan_decision_id.to_string(),
                json!({
                    "id": self.plan_decision_id.to_string(),
                    "decision": "resume",
                    "plan_summary": "Approved implementation plan preserved across deadline reconcile.",
                }),
            );
        }
        let mut task = json!({
            "id": self.task_id.to_string(),
            "task_id": self.task_id.to_string(),
            "correlation_id": self.correlation_id,
            "workflow_id": self.workflow_id.to_string(),
            "root_task_id": self.task_id.to_string(),
            "project_alias": PROJECT,
            "base_revision": BASE_REV,
            "mode": "implement",
            "agent_profile": "codex-author",
            "pinned_recipe": impl_recipe,
            "recipe_digest": impl_digest,
            "prompt": "Implement reconciled work",
            "acceptance_criteria": "Tests pass",
            "task_kind": "feature",
            "status": "queued",
            "revision": 1,
            "created_at": "2026-11-27T00:00:00+00:00",
            "workflow_required": true,
        });
        if with_plan {
            task["plan_decision_id"] = json!(self.plan_decision_id.to_string());
        }
        db.tasks.insert(self.task_id.to_string(), task);
        record_event(
            &mut db,
            PROJECT,
            self.task_id,
            "queued",
            json!({
                "correlation_id": self.correlation_id,
                "mode": "implement",
                "revision": 1,
            }),
            &Actor::new(ActorKind::Operator, "forge-owner"),
            None,
            None,
            true,
        );
        if with_open_retry {
            db.retry_events.insert(
                self.retry_event_id.to_string(),
                json!({
                    "id": self.retry_event_id.to_string(),
                    "event_id": self.retry_event_id.to_string(),
                    "owner_id": "forge-owner",
                    "project_alias": PROJECT,
                    "scope_kind": "native_workflow",
                    "scope_id": self.workflow_id.to_string(),
                    "kind": "native_deadline",
                    "source_id": self.task_id.to_string(),
                    "digest": "d".repeat(64),
                    "phase_id": "implement",
                    "used": 1,
                    "limit": 20,
                    "status": "open",
                }),
            );
        }
        Ok(())
    }

    fn workflow_store(&self) -> WorkflowStore {
        let built = self.worker.as_ref().expect("worker assembled");
        let policy_digest = built.config.policy_digest();
        let profile = CatalogProfile {
            execution_enabled: true,
            backend: "codex".to_string(),
            model: "gpt-5".to_string(),
            backup_models: Vec::new(),
            quota_handoff_profile: None,
        };
        let profiles = vec![
            ("codex-author".to_string(), profile.clone()),
            ("codex-reviewer".to_string(), profile),
        ];
        let config = CoordinatorConfig {
            owner: "forge-owner".to_string(),
            allowed_projects: vec![PROJECT.to_string()],
            allowed_modes: vec!["plan".into(), "review".into(), "implement".into()],
            max_pending: 8,
            profiles: profiles.clone(),
            project_workflows: vec![(
                PROJECT.to_string(),
                ProjectWorkflowPolicy::new("codex-author", "codex-reviewer", 3, false)
                    .expect("valid project policy"),
            )],
            repair_policy: json!({}),
            workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
        };
        WorkflowStore::new(
            config,
            Box::new(ReconcileCatalog {
                policy_digest,
                profiles,
            }),
            Box::new(SagaTxFactory {
                db: self.db.clone(),
            }),
            Box::new(NoopDecisions),
            Box::new(native),
            true,
        )
    }
}

#[test]
fn saga_native_reconcile_feature() {
    let steps = Steps::<World>::new()
        .given(
            "a native worker with a live systemd supervisor can share state with the workflow store",
            |w, _| w.assemble(),
        )
        .given(
            "an implement task with an approved plan can hit its attempt deadline while its scope remains live",
            |w, _| {
                w.seed_implement_task(true, false)?;
                let sup = w
                    .worker
                    .as_ref()
                    .ok_or("worker missing")?
                    .supervisor_exec
                    .clone();
                // Keep PID 4242 alive even after `systemctl stop` until tick 2 clears it.
                sup.set_auto_stop(false);
                let sup_for_run = sup.clone();
                let db_for_run = w.db.clone();
                w.script.push(Box::new(move |lease, _ws, _stop, _ctx| {
                    if let Some(a) = lock_db(&db_for_run).attempts.get_mut(&lease.attempt_id) {
                        a["deadline_exceeded"] = json!(true);
                    }
                    sup_for_run
                        .set_unit_live(&lease.unit_name, 4242)
                        .map_err(forge_work_worker::error::WorkerError::Protocol)?;
                    Ok(CliOutcome {
                        status: "needs_reconcile".to_string(),
                        text: String::new(),
                        conversation_id: None,
                        usage: None,
                        summary: "Attempt exceeded deadline while scope PID 4242 remained live."
                            .to_string(),
                        stop_proof: unstopped_proof(lease),
                        fresh_session: true,
                        quota_diagnostic: None,
                    })
                }));
                Ok(())
            },
        )
        .given(
            "a running attempt can lose its lease after a worker crash",
            |w, _| {
                w.seed_implement_task(false, false)?;
                let built = w.worker.as_ref().ok_or("worker missing")?;
                let mut store = SagaWorkerStore::new(w.db.clone(), built.config.clone());
                let lease = store
                    .claim(
                        "crashed-worker",
                        &Uuid::new_v4().to_string(),
                        &["codex-author".to_string()],
                    )
                    .map_err(|e| format!("claim failed: {e}"))?
                    .ok_or("expected claim")?;
                // Simulate crash: worker never publishes, lease expires server-side.
                let mut db = lock_db(&w.db);
                db.attempts
                    .get_mut(&lease.attempt_id)
                    .ok_or("attempt missing")?["lease_expired"] = json!(true);
                Ok(())
            },
        )
        .given(
            "the workflow can hold an open retry event when the runner returns a fatal error",
            |w, _| {
                w.seed_implement_task(false, true)?;
                w.script
                    .push_fatal_error("Unrecoverable fatal coding agent crash.");
                Ok(())
            },
        )
        .when(
            "the worker runs the task and records an unverified deadline stop",
            |w, _| {
                let built = w.worker.as_mut().ok_or("worker missing")?;
                let claimed = built
                    .worker
                    .run_once()
                    .map_err(|e| format!("initial deadline run_once failed: {e}"))?;
                ensure(claimed, "worker must claim task")?;
                let db = lock_db(&w.db);
                let attempt_id = db.tasks[&w.task_id.to_string()]["latest_attempt_id"]
                    .as_str()
                    .ok_or("missing attempt_id")?
                    .to_string();
                w.active_unit = db.attempts[&attempt_id]["unit_name"]
                    .as_str()
                    .map(str::to_string);
                Ok(())
            },
        )
        .when(
            "reconciliation runs on tick one while the process identifier is still active",
            |w, _| {
                let built = w.worker.as_mut().ok_or("worker missing")?;
                // run_once calls reconcile_pending() then tries to claim.
                let claimed = built
                    .worker
                    .run_once()
                    .map_err(|e| format!("tick 1 run_once failed: {e}"))?;
                ensure(!claimed, "tick 1 must not duplicate-claim while live PID holds scope")?;
                w.receipts_after_tick1 = lock_db(&w.db).receipts.len();
                w.claims_after_tick1 = w.script.invocations().len();
                Ok(())
            },
        )
        .when(
            "the scope exits with empty cgroup and reconciliation runs on tick two followed by resumption and re-execution",
            |w, _| {
                let unit = w.active_unit.clone().ok_or("active unit missing")?;
                let observed_plan = std::sync::Arc::new(std::sync::Mutex::new(None));
                let observed_clone = observed_plan.clone();
                w.script.push(Box::new(move |lease, _ws, _stop, ctx| {
                    *observed_clone.lock().unwrap() = ctx.plan.clone();
                    Ok(CliOutcome {
                        status: "awaiting_review".to_string(),
                        text: "Implemented cleanly after verified deadline stop.".to_string(),
                        conversation_id: None,
                        usage: None,
                        summary: "Completed after verified deadline reconcile.".to_string(),
                        stop_proof: saga_worker_harness::stopped_proof(lease),
                        fresh_session: true,
                        quota_diagnostic: None,
                    })
                }));

                let built = w.worker.as_mut().ok_or("worker missing")?;
                built.supervisor_exec.set_unit_stopped(&unit)?;
                built
                    .worker
                    .reconcile_pending()
                    .map_err(|e| format!("tick 2 reconcile_pending failed: {e}"))?;

                let (rev, receipt_id, impl_recipe) = {
                    let db = lock_db(&w.db);
                    let task = &db.tasks[&w.task_id.to_string()];
                    let rev = task["revision"].as_i64().ok_or("missing revision")?;
                    let receipt_str = task["reconciliation_receipt_id"]
                        .as_str()
                        .ok_or("tick 2 must persist reconciliation_receipt_id")?;
                    let receipt = &db.receipts[receipt_str];
                    let rec_rev = receipt["task_revision"].as_i64();
                    let receipt_uuid = Uuid::parse_str(receipt_str).map_err(|e| e.to_string())?;
                    let recipe =
                        pinned_recipe_for(&built.config, "codex-author", None, "implement")?;
                    (rev, (receipt_uuid, rec_rev), recipe)
                };
                w.tick2_expected_revision = Some(rev);
                w.tick2_receipt_revision = receipt_id.1;

                let digest = sha256_canonical(&impl_recipe);
                let pinned = PinnedRecipe::parse(&impl_recipe, &digest, &native)
                    .map_err(|e| format!("parse pinned recipe: {e}"))?;
                let req = ResumeRequest {
                    project_alias: PROJECT.to_string(),
                    task_id: w.task_id,
                    expected_revision: rev,
                    reconciliation_receipt_id: receipt_id.0,
                    agent_profile: "codex-author".to_string(),
                    recipe_digest: digest,
                    idempotency_key: "deadline-requeue-1".to_string(),
                    note: "Re-queued after verified stop proof.".to_string(),
                    actor: Actor::new(ActorKind::Coordinator, "workflow-coordinator"),
                    allowed_modes: vec!["implement".to_string()],
                };
                {
                    let mut db = lock_db(&w.db);
                    apply_resume_transition(&mut db, &req, &pinned)
                        .map_err(|e| format!("resume after reconcile failed: {e}"))?;
                }
                let claimed = built
                    .worker
                    .run_once()
                    .map_err(|e| format!("re-execution run_once failed: {e}"))?;
                ensure(claimed, "worker must re-claim once after verified stop proof")?;
                w.observed_plan_on_reexec = observed_plan.lock().unwrap().clone();
                Ok(())
            },
        )
        .when("the recovery worker runs pending reconciliation", |w, _| {
            let built = w.worker.as_mut().ok_or("worker missing")?;
            built
                .worker
                .reconcile_pending()
                .map_err(|e| format!("reconcile_pending failed: {e}"))
        })
        .when("the worker runs the fatal attempt and the coordinator ticks", |w, _| {
            let built = w.worker.as_mut().ok_or("worker missing")?;
            let claimed = built
                .worker
                .run_once()
                .map_err(|e| format!("fatal run_once failed: {e}"))?;
            ensure(claimed, "worker must claim fatal task")?;
            let store = w.workflow_store();
            let _ = store
                .claim("saga-coordinator")
                .map_err(|e| format!("coordinator tick failed: {e}"))?;
            Ok(())
        })
        .then(
            "tick one records zero reconciliation receipts and zero duplicate claims",
            |w, _| {
                ensure(
                    w.receipts_after_tick1 == 0,
                    format!(
                        "tick 1 must refuse stop proof with 0 receipts, got {}",
                        w.receipts_after_tick1
                    ),
                )?;
                ensure(
                    w.claims_after_tick1 == 1,
                    format!(
                        "tick 1 must not duplicate-claim while PID is live, got {} invocations",
                        w.claims_after_tick1
                    ),
                )
            },
        )
        .then(
            "tick two writes a reconciliation receipt at the exact task revision and preserves the approved plan",
            |w, _| {
                ensure(
                    w.tick2_receipt_revision == w.tick2_expected_revision
                        && w.tick2_receipt_revision.is_some(),
                    format!(
                        "receipt revision {:?} != task revision {:?}",
                        w.tick2_receipt_revision, w.tick2_expected_revision
                    ),
                )?;
                ensure(
                    w.observed_plan_on_reexec.as_ref().and_then(|p| p["id"].as_str())
                        == Some(w.plan_decision_id.to_string().as_str()),
                    format!(
                        "approved plan_decision_id must be preserved on re-claim, got {:?}",
                        w.observed_plan_on_reexec
                    ),
                )?;
                let built = w.worker.as_ref().ok_or("worker missing")?;
                ensure(
                    built.workspaces.active_leases() == 0,
                    "workspace leases must not leak across deadline reconcile",
                )
            },
        )
        .then(
            "the ordered event stream records deadline needs reconcile then resumed then awaiting review under one correlation id",
            |w, _| {
                let db = lock_db(&w.db);
                let kinds = db.event_kinds(w.task_id);
                ensure(
                    kinds
                        == vec![
                            "queued",
                            "started",
                            "checkpoint",
                            "needs_reconcile",
                            "resumed",
                            "started",
                            "checkpoint",
                            "awaiting_review",
                        ],
                    format!("unexpected deadline reconcile stream: {kinds:?}"),
                )?;
                let events = db.task_events(w.task_id);
                for ev in &events {
                    ensure(
                        ev["correlation_id"].as_str() == Some(w.correlation_id.as_str()),
                        format!("event {} mismatched correlation_id", ev["kind"]),
                    )?;
                }
                let nr = events
                    .iter()
                    .find(|e| e["kind"] == json!("needs_reconcile"))
                    .ok_or("missing needs_reconcile event")?;
                let cause_str = nr["cause"].as_str().ok_or("missing cause on needs_reconcile")?;
                let parsed = Cause::parse(cause_str).ok_or("invalid cause on needs_reconcile")?;
                ensure(
                    parsed == Cause::DeadlineExceeded
                        && parsed.allowed_for(EventKind::NeedsReconcile),
                    format!("expected deadline_exceeded cause, got {cause_str}"),
                )
            },
        )
        .then(
            "the task settles into needs reconcile with a structured lease lost cause",
            |w, _| {
                let db = lock_db(&w.db);
                ensure(
                    db.tasks[&w.task_id.to_string()]["status"] == json!("needs_reconcile"),
                    "crashed task must be needs_reconcile",
                )?;
                let kinds = db.event_kinds(w.task_id);
                ensure(
                    kinds == vec!["queued", "started", "needs_reconcile"],
                    format!("unexpected crash event stream: {kinds:?}"),
                )?;
                let nr = db
                    .task_events(w.task_id)
                    .into_iter()
                    .find(|e| e["kind"] == json!("needs_reconcile"))
                    .ok_or("missing needs_reconcile event")?;
                let cause_str = nr["cause"].as_str().ok_or("missing cause")?;
                let parsed = Cause::parse(cause_str).ok_or("invalid cause")?;
                ensure(
                    parsed == Cause::LeaseLost && parsed.allowed_for(EventKind::NeedsReconcile),
                    format!("expected lease_lost cause, got {cause_str}"),
                )
            },
        )
        .then(
            "a reconciliation receipt is written at the current revision under one correlation id",
            |w, _| {
                let built = w.worker.as_ref().ok_or("worker missing")?;
                ensure(
                    built.workspaces.active_leases() == 0,
                    "workspace lease must be released after reconcile_pending",
                )?;
                let db = lock_db(&w.db);
                let task = &db.tasks[&w.task_id.to_string()];
                let receipt_id = task["reconciliation_receipt_id"]
                    .as_str()
                    .ok_or("missing reconciliation_receipt_id")?;
                let receipt = &db.receipts[receipt_id];
                ensure(
                    receipt["task_revision"] == task["revision"],
                    "receipt task_revision must equal task revision",
                )?;
                for ev in db.task_events(w.task_id) {
                    ensure(
                        ev["correlation_id"].as_str() == Some(w.correlation_id.as_str()),
                        "all events must share one correlation_id",
                    )?;
                }
                Ok(())
            },
        )
        .then(
            "the task lands in failed with a structured failure cause under one correlation id",
            |w, _| {
                let db = lock_db(&w.db);
                ensure(
                    db.tasks[&w.task_id.to_string()]["status"] == json!("failed"),
                    "fatal task must land in failed",
                )?;
                let kinds = db.event_kinds(w.task_id);
                ensure(
                    kinds.starts_with(&[
                        "queued".to_string(),
                        "started".to_string(),
                        "checkpoint".to_string(),
                        "failed".to_string(),
                    ]),
                    format!("unexpected fatal failure event stream: {kinds:?}"),
                )?;
                let events = db.task_events(w.task_id);
                for ev in &events {
                    ensure(
                        ev["correlation_id"].as_str() == Some(w.correlation_id.as_str()),
                        "all fatal-path events must share one correlation_id",
                    )?;
                }
                let failed_ev = events
                    .iter()
                    .find(|e| e["kind"] == json!("failed"))
                    .ok_or("missing failed event")?;
                let cause_str = failed_ev["cause"].as_str().ok_or("missing cause on failed")?;
                let parsed = Cause::parse(cause_str).ok_or("invalid cause on failed")?;
                ensure(
                    parsed.allowed_for(EventKind::Failed),
                    format!("cause {cause_str} must satisfy EventKind::Failed"),
                )
            },
        )
        .then(
            "the open retry event is resolved and the workflow phase becomes escalated with zero leaked leases",
            |w, _| {
                let built = w.worker.as_ref().ok_or("worker missing")?;
                ensure(
                    built.workspaces.active_leases() == 0,
                    "workspace lease must be released on fatal failure",
                )?;
                let db = lock_db(&w.db);
                let retry = &db.retry_events[&w.retry_event_id.to_string()];
                ensure(
                    retry["status"] == json!("resolved"),
                    format!("open retry event must be resolved, got {}", retry["status"]),
                )?;
                let wf = &db.workflows[&w.workflow_id.to_string()];
                ensure(
                    wf["phase"] == json!("escalated"),
                    format!("workflow phase must become escalated, got {}", wf["phase"]),
                )
            },
        );

    verify(FEATURE, &steps).expect("saga_native_reconcile.feature passed");
}
