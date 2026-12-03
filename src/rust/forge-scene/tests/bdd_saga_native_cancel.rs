//! Bindings for features/saga_native_cancel.feature (Scenario 7):
//! Worker claims a task (`started`), owner requests cancellation mid-run with
//! `Cause::OperatorRequest` (`cancel_requested`), active attempt observes
//! `cancellation_requested() == true`, real `SystemdSupervisor::stop()` proves
//! the scope stopped, `CodingWorker` publishes `cancelled` with structured
//! cause and releases the workspace lease, and `WorkflowStore::claim` settles
//! the workflow to terminal `cancelled`.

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
use forge_work_worker::ports_runtime::{ProcessCommandPort, SupervisorPort};
use forge_work_worker::ports_store::WorkerStorePort;
use forge_work_worker::supervisor::SystemdSupervisor;
use forge_work_worker::types::CliOutcome;
use saga_worker_harness::saga_harness::{
    lock_db, record_event, shared_db, SagaTxFactory, SharedDb,
};
use saga_worker_harness::{
    build_coding_worker, pinned_recipe_for, saga_worker_config, BuiltWorker, ManualClock,
    ProfileSpec, RunnerScript, SafeTempDir, SagaWorkerStore,
};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/saga_native_cancel.feature");
const PROJECT: &str = "homelab";
const BASE_REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn native(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

struct CancelCatalog {
    policy_digest: String,
    profiles: Vec<(String, CatalogProfile)>,
}

impl WorkflowCatalog for CancelCatalog {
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
    correlation_id: String,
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
            correlation_id: Uuid::new_v4().to_string(),
        }
    }
}

impl World {
    fn assemble(&mut self) -> Result<(), String> {
        let root = SafeTempDir::new("saga-native-cancel")?;
        let cfg = saga_worker_config(
            &root,
            "worker-cancel-1",
            "forge-owner",
            PROJECT,
            &[ProfileSpec::codex_author(), ProfileSpec::codex_reviewer()],
        )?;
        let plan_recipe = pinned_recipe_for(&cfg, "codex-author", None, "plan")?;
        let impl_recipe = pinned_recipe_for(&cfg, "codex-author", None, "implement")?;
        let rev_recipe = pinned_recipe_for(&cfg, "codex-reviewer", None, "review")?;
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

        {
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
            db.tasks.insert(
                self.task_id.to_string(),
                json!({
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
                    "prompt": "Implement work that operator cancels mid-run",
                    "acceptance_criteria": "Stops cleanly on cancel",
                    "task_kind": "feature",
                    "status": "queued",
                    "revision": 1,
                    "created_at": "2026-11-27T00:00:00+00:00",
                    "workflow_required": true,
                }),
            );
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
        }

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
            Box::new(CancelCatalog {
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
fn saga_native_cancel_feature() {
    let steps = Steps::<World>::new()
        .given(
            "a native coding worker can share cancellation state with the workflow store",
            |w, _| w.assemble(),
        )
        .given(
            "an owner cancellation with an operator request cause can arrive while the attempt is running",
            |w, _| {
                let db_for_run = w.db.clone();
                let built = w.worker.as_ref().ok_or("worker missing")?;
                let cfg_for_run = built.config.clone();
                let sup_exec = built.supervisor_exec.clone();
                let task_uuid = w.task_id;
                w.script.push(Box::new(move |lease, _ws, _stop, _ctx| {
                    // Simulate live scope, then owner submits cancel_requested with Cause::OperatorRequest.
                    sup_exec
                        .set_unit_live(&lease.unit_name, 7777)
                        .map_err(forge_work_worker::error::WorkerError::Protocol)?;
                    {
                        let mut db = lock_db(&db_for_run);
                        let now = db.now_iso();
                        let rev = db.tasks[&lease.task_id]["revision"].as_i64().unwrap_or(2);
                        let next_rev = rev + 1;
                        if let Some(task) = db.tasks.get_mut(&lease.task_id) {
                            task["cancel_requested"] = json!(true);
                            task["revision"] = json!(next_rev);
                            task["updated_at"] = json!(now);
                        }
                        record_event(
                            &mut db,
                            PROJECT,
                            task_uuid,
                            "cancel_requested",
                            json!({
                                "attempt_id": lease.attempt_id,
                                "revision": next_rev,
                            }),
                            &Actor::new(ActorKind::Operator, "forge-owner"),
                            Some("operator_request"),
                            Some("Operator cancelled active attempt."),
                            false,
                        );
                    }
                    // Active attempt polls cancellation_requested() over the shared store.
                    let mut store = SagaWorkerStore::new(db_for_run.clone(), cfg_for_run.clone());
                    let requested = store.cancellation_requested(lease)?;
                    if !requested {
                        return Err(forge_work_worker::error::WorkerError::Protocol(
                            "expected cancellation_requested() to return true".into(),
                        ));
                    }
                    // Real SystemdSupervisor::stop() stops the live unit and proves scope stopped.
                    let mut sup = SystemdSupervisor::new(
                        cfg_for_run.clone(),
                        Box::new(ProcessCommandPort::new(sup_exec.clone())),
                        None,
                    )
                    .with_cgroup_root(sup_exec.cgroup_root());
                    let proof = sup.stop(&lease.unit_name)?;
                    Ok(CliOutcome {
                        status: "cancelled".to_string(),
                        text: String::new(),
                        conversation_id: None,
                        usage: None,
                        summary: "Active attempt stopped on operator cancellation request."
                            .to_string(),
                        stop_proof: proof,
                        fresh_session: true,
                        quota_diagnostic: None,
                    })
                }));
                Ok(())
            },
        )
        .when(
            "the worker runs the task as the owner cancels it and the coordinator ticks",
            |w, _| {
                let built = w.worker.as_mut().ok_or("worker missing")?;
                let claimed = built
                    .worker
                    .run_once()
                    .map_err(|e| format!("cancel run_once failed: {e}"))?;
                ensure(claimed, "worker must claim the active task")?;
                let store = w.workflow_store();
                let _ = store
                    .claim("saga-coordinator")
                    .map_err(|e| format!("coordinator tick failed: {e}"))?;
                Ok(())
            },
        )
        .then(
            "the task and workflow both settle into terminal cancelled",
            |w, _| {
                let db = lock_db(&w.db);
                ensure(
                    db.tasks[&w.task_id.to_string()]["status"] == json!("cancelled"),
                    format!(
                        "expected task status cancelled, got {}",
                        db.tasks[&w.task_id.to_string()]["status"]
                    ),
                )?;
                ensure(
                    db.workflows[&w.workflow_id.to_string()]["phase"] == json!("cancelled"),
                    format!(
                        "expected workflow phase cancelled, got {}",
                        db.workflows[&w.workflow_id.to_string()]["phase"]
                    ),
                )
            },
        )
        .then(
            "the ordered event stream records cancel requested and cancelled with structured causes under one correlation id",
            |w, _| {
                let db = lock_db(&w.db);
                let kinds = db.event_kinds(w.task_id);
                ensure(
                    kinds
                        == vec![
                            "queued",
                            "started",
                            "checkpoint",
                            "cancel_requested",
                            "cancelled",
                            "checkpoint",
                        ],
                    format!("unexpected cancel event stream: {kinds:?}"),
                )?;
                let events = db.task_events(w.task_id);
                for ev in &events {
                    ensure(
                        ev["correlation_id"].as_str() == Some(w.correlation_id.as_str()),
                        format!("event {} mismatched correlation_id", ev["kind"]),
                    )?;
                }
                for (kind_str, ev_kind) in [
                    ("cancel_requested", EventKind::CancelRequested),
                    ("cancelled", EventKind::Cancelled),
                ] {
                    let ev = events
                        .iter()
                        .find(|e| e["kind"] == json!(kind_str))
                        .ok_or_else(|| format!("missing {kind_str} event"))?;
                    let cause_str = ev["cause"]
                        .as_str()
                        .ok_or_else(|| format!("missing cause on {kind_str}"))?;
                    let parsed = Cause::parse(cause_str)
                        .ok_or_else(|| format!("invalid cause {cause_str}"))?;
                    ensure(
                        parsed == Cause::OperatorRequest && parsed.allowed_for(ev_kind),
                        format!("cause {cause_str} invalid for {kind_str}"),
                    )?;
                }
                Ok(())
            },
        )
        .then(
            "the supervisor stop proof is verified and zero workspace leases remain active",
            |w, _| {
                let built = w.worker.as_ref().ok_or("worker missing")?;
                ensure(
                    built.workspaces.active_leases() == 0,
                    "workspace lease must be released on cancel",
                )?;
                let cmds = built.supervisor_exec.recorded_commands();
                ensure(
                    cmds.iter().any(|c| c.iter().any(|arg| arg == "stop")),
                    "SystemdSupervisor::stop must have invoked systemctl stop",
                )?;
                let db = lock_db(&w.db);
                let attempt_id = db.tasks[&w.task_id.to_string()]["latest_attempt_id"]
                    .as_str()
                    .ok_or("missing latest_attempt_id")?;
                ensure(
                    db.attempts[attempt_id]["stop_proof"]["scope_stopped"] == json!(true),
                    "attempt stop proof must verify scope stopped",
                )
            },
        );

    verify(FEATURE, &steps).expect("saga_native_cancel.feature passed");
}
