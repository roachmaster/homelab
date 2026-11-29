//! Bindings for features/saga_native_recovery.feature (Scenarios 2-4):
//! - Quota exhaustion -> real `ProviderCooldown` withhold (0 primary claims) ->
//!   real `WorkflowStore::recover_model_route` -> backup model claim & complete.
//! - `blocked_permission` -> coordinator skips auto-retry -> owner resume -> re-claim.
//! - `blocked_auth` -> coordinator skips auto-retry -> owner resume -> re-claim.

#[path = "saga_worker_harness.rs"]
mod saga_worker_harness;

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::{sha256_canonical, ModelRoute, ModelRouteEvidence};
use forge_work::model_route::QuotaProofPort;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_error::WorkError;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{CoordinatorConfig, WorkflowDecisionPort, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use forge_work_worker::quota::parse_quota_summary;
use saga_worker_harness::saga_harness::{
    apply_resume_transition, lock_db, record_event, shared_db, SagaTxFactory, SharedDb,
};
use saga_worker_harness::{
    build_coding_worker, pinned_recipe_for, saga_worker_config, BuiltWorker, ManualClock,
    ProfileSpec, RunnerScript, SafeTempDir,
};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/saga_native_recovery.feature");
const PROJECT: &str = "homelab";
const BASE_REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PRIMARY_MODEL: &str = "gemini-primary";
const BACKUP_MODEL: &str = "gemini-backup";

fn native(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

struct RecoveryCatalog {
    policy_digest: String,
    profiles: Vec<(String, CatalogProfile)>,
}

impl RecoveryCatalog {
    fn recipe_doc(&self, alias: &str, mode: &str, model: &str) -> Value {
        let backend = if alias == "codex-reviewer" {
            "codex"
        } else {
            "antigravity"
        };
        json!({
            "version": 2,
            "backend": backend,
            "model": model,
            "resource_profile": "forge-coding-v10",
            "mode": mode,
            "generation_token_limit": Value::Null,
            "policy_digest": self.policy_digest,
        })
    }
}

impl WorkflowCatalog for RecoveryCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        self.profiles
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, profile)| profile.clone())
    }

    fn resolve(
        &self,
        alias: &str,
        mode: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let model = if alias == "codex-reviewer" {
            "gpt-5"
        } else {
            PRIMARY_MODEL
        };
        let recipe = self.recipe_doc(alias, mode, model);
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, native_matcher).ok()
    }

    fn resolve_backup(
        &self,
        alias: &str,
        mode: &str,
        model: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = self.recipe_doc(alias, mode, model);
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, native_matcher).ok()
    }

    fn resolve_handoff(
        &self,
        alias: &str,
        mode: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<(String, PinnedRecipe)> {
        let recipe = self.recipe_doc(alias, mode, PRIMARY_MODEL);
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, native_matcher)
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

struct RouteProof {
    evidence: ModelRouteEvidence,
}

impl QuotaProofPort for RouteProof {
    fn acquire(
        &self,
        _command: &ModelRoute,
        _task: &Value,
        _attempt: &Value,
        _workflow: &Value,
        _catalog: &dyn WorkflowCatalog,
    ) -> Result<ModelRouteEvidence, WorkError> {
        Ok(self.evidence.clone())
    }
}

struct World {
    root: Option<SafeTempDir>,
    db: SharedDb,
    script: RunnerScript,
    backup_script: RunnerScript,
    clock: ManualClock,
    worker: Option<BuiltWorker>,
    backup_worker: Option<BuiltWorker>,
    workflow_id: Uuid,
    task_id: Uuid,
    probe_task_id: Option<Uuid>,
    correlation_id: String,
    withheld_claim_result: Option<bool>,
    auto_recovery_actions_before_owner: usize,
    status_before_owner: String,
}

impl Default for World {
    fn default() -> Self {
        Self {
            root: None,
            db: shared_db(),
            script: RunnerScript::new(),
            backup_script: RunnerScript::new(),
            clock: ManualClock::new(1_700_000_000.0),
            worker: None,
            backup_worker: None,
            workflow_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            probe_task_id: None,
            correlation_id: Uuid::new_v4().to_string(),
            withheld_claim_result: None,
            auto_recovery_actions_before_owner: 0,
            status_before_owner: String::new(),
        }
    }
}

impl World {
    fn assemble(&mut self) -> Result<(), String> {
        let root = SafeTempDir::new("saga-native-recovery")?;
        let cfg = saga_worker_config(
            &root,
            "worker-recovery-1",
            "forge-owner",
            PROJECT,
            &[
                ProfileSpec::agy_author_with_backup(PRIMARY_MODEL, BACKUP_MODEL),
                ProfileSpec::codex_reviewer(),
            ],
        )?;
        let primary_recipe = pinned_recipe_for(&cfg, "agy-author", Some(PRIMARY_MODEL), "plan")?;
        let primary_digest = sha256_canonical(&primary_recipe);
        let impl_recipe = pinned_recipe_for(&cfg, "agy-author", Some(PRIMARY_MODEL), "implement")?;
        let impl_digest = sha256_canonical(&impl_recipe);
        let rev_recipe = pinned_recipe_for(&cfg, "codex-reviewer", None, "review")?;
        let rev_digest = sha256_canonical(&rev_recipe);

        let mut snapshot = json!({
            "author_profile": "agy-author",
            "reviewer_profile": "codex-reviewer",
            "recipes": {
                "author_plan": {"recipe": primary_recipe, "digest": primary_digest},
                "author_implement": {"recipe": impl_recipe, "digest": impl_digest},
                "reviewer_review": {"recipe": rev_recipe, "digest": rev_digest},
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
                    "phase": "plan",
                    "enabled": true,
                    "snapshot": snapshot,
                    "policy_digest": snapshot["policy_digest"],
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
                    "mode": "plan",
                    "agent_profile": "agy-author",
                    "pinned_recipe": primary_recipe,
                    "recipe_digest": primary_digest,
                    "prompt": "Plan recovery saga",
                    "acceptance_criteria": "Recovers cleanly",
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
                    "agent_profile": "agy-author",
                    "mode": "plan",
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
            self.clock.clone(),
        )?;
        let backup_cfg = saga_worker_config(
            &root,
            "worker-recovery-backup",
            "forge-owner",
            PROJECT,
            &[
                ProfileSpec {
                    alias: "agy-author".to_string(),
                    backend: "antigravity".to_string(),
                    model: BACKUP_MODEL.to_string(),
                    modes: vec!["plan".into(), "implement".into()],
                    backup_models: Vec::new(),
                    branch: None,
                },
                ProfileSpec::codex_reviewer(),
            ],
        )?;
        let mut backup_built = build_coding_worker(
            self.db.clone(),
            &root,
            backup_cfg,
            PROJECT,
            BASE_REV,
            self.backup_script.clone(),
            self.clock.clone(),
        )?;
        backup_built
            .worker
            .advertise()
            .map_err(|e| format!("backup advertise: {e}"))?;
        self.worker = Some(built);
        self.backup_worker = Some(backup_built);
        self.root = Some(root);
        Ok(())
    }

    fn workflow_store(&self) -> WorkflowStore {
        let built = self.worker.as_ref().expect("worker assembled");
        let policy_digest = built.config.policy_digest();
        let profiles = vec![
            (
                "agy-author".to_string(),
                CatalogProfile {
                    execution_enabled: true,
                    backend: "antigravity".to_string(),
                    model: PRIMARY_MODEL.to_string(),
                    backup_models: vec![BACKUP_MODEL.to_string()],
                    quota_handoff_profile: None,
                },
            ),
            (
                "codex-reviewer".to_string(),
                CatalogProfile {
                    execution_enabled: true,
                    backend: "codex".to_string(),
                    model: "gpt-5".to_string(),
                    backup_models: Vec::new(),
                    quota_handoff_profile: None,
                },
            ),
        ];
        let config = CoordinatorConfig {
            owner: "forge-owner".to_string(),
            allowed_projects: vec![PROJECT.to_string()],
            allowed_modes: vec!["plan".into(), "review".into(), "implement".into()],
            max_pending: 8,
            profiles: profiles.clone(),
            project_workflows: vec![(
                PROJECT.to_string(),
                ProjectWorkflowPolicy::new("agy-author", "codex-reviewer", 3, false)
                    .expect("valid project policy"),
            )],
            repair_policy: json!({}),
            workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
        };
        WorkflowStore::new(
            config,
            Box::new(RecoveryCatalog {
                policy_digest,
                profiles,
            }),
            Box::new(SagaTxFactory {
                db: self.db.clone(),
            }),
            Box::new(SagaDecisions),
            Box::new(native),
            true,
        )
    }

    fn build_route_command_from_db(
        &self,
        target_model: &str,
    ) -> Result<(ModelRoute, RouteProof), String> {
        let db = lock_db(&self.db);
        let task = &db.tasks[&self.task_id.to_string()];
        let revision = task["revision"].as_i64().ok_or("missing revision")?;
        let attempt_id_str = task["latest_attempt_id"]
            .as_str()
            .ok_or("missing latest_attempt_id")?;
        let receipt_id_str = task["reconciliation_receipt_id"]
            .as_str()
            .ok_or("missing reconciliation_receipt_id")?;
        let attempt = &db.attempts[attempt_id_str];
        let summary = attempt["summary"].as_str().unwrap_or("");
        let error_sha256 = parse_quota_summary(summary)
            .and_then(|d| d["error_sha256"].as_str().map(str::to_string))
            .unwrap_or_else(|| "a".repeat(64));
        let recipe_digest = task["recipe_digest"]
            .as_str()
            .ok_or("missing recipe_digest")?
            .to_string();

        let attempt_id = Uuid::parse_str(attempt_id_str).map_err(|e| e.to_string())?;
        let receipt_id = Uuid::parse_str(receipt_id_str).map_err(|e| e.to_string())?;
        let command = ModelRoute::new(
            PROJECT,
            self.task_id,
            attempt_id,
            revision,
            receipt_id,
            target_model,
            "native-recovery-route-1",
            "Recover quota exhaustion onto ready backup model",
        )
        .map_err(|e| e.to_string())?;
        let proof = RouteProof {
            evidence: ModelRouteEvidence {
                task_id: self.task_id,
                attempt_id,
                source_revision: revision,
                recipe_digest,
                model: target_model.to_string(),
                source_config_sha256: "f".repeat(64),
                error_sha256,
                audit_sha256: "9".repeat(64),
            },
        };
        Ok((command, proof))
    }

    fn owner_resume(&self) -> Result<(), String> {
        let built = self.worker.as_ref().ok_or("worker missing")?;
        let (revision, receipt_id, recipe_doc) = {
            let db = lock_db(&self.db);
            let task = &db.tasks[&self.task_id.to_string()];
            let rev = task["revision"].as_i64().ok_or("missing revision")?;
            let receipt_str = task["reconciliation_receipt_id"]
                .as_str()
                .ok_or("missing reconciliation_receipt_id")?;
            let receipt_uuid = Uuid::parse_str(receipt_str).map_err(|e| e.to_string())?;
            let recipe =
                pinned_recipe_for(&built.config, "agy-author", Some(PRIMARY_MODEL), "plan")?;
            (rev, receipt_uuid, recipe)
        };
        let digest = sha256_canonical(&recipe_doc);
        let pinned = PinnedRecipe::parse(&recipe_doc, &digest, &native)
            .map_err(|e| format!("parse pinned recipe: {e}"))?;
        let request = ResumeRequest {
            project_alias: PROJECT.to_string(),
            task_id: self.task_id,
            expected_revision: revision,
            reconciliation_receipt_id: receipt_id,
            agent_profile: "agy-author".to_string(),
            recipe_digest: digest,
            idempotency_key: "owner-resume-key-1".to_string(),
            note: "Owner resolved block and resumed task.".to_string(),
            actor: Actor::new(ActorKind::Operator, "forge-owner"),
            allowed_modes: vec!["plan".to_string()],
        };
        let mut db = lock_db(&self.db);
        apply_resume_transition(&mut db, &request, &pinned)
            .map_err(|e| format!("owner resume transition failed: {e}"))?;
        Ok(())
    }
}

#[test]
fn saga_native_recovery_feature() {
    let steps = Steps::<World>::new()
        .given(
            "a native worker with a primary and backup model can share state with the workflow store",
            |w, _| w.assemble(),
        )
        .given(
            "the scripted coding runner can fail with provider quota exhaustion and then finish on the backup model",
            |w, _| {
                w.script
                    .push_quota_blocked("Error: usage_limit_reached. Resets in 30m.");
                w.backup_script.push_succeed(
                    "# Backup Model Plan\nCompleted cleanly on gemini-backup.",
                    "Plan completed on backup model.",
                );
                Ok(())
            },
        )
        .given(
            "the scripted coding runner can report a permission block and then finish after owner resumption",
            |w, _| {
                w.script
                    .push_blocked_permission("Workspace command requires operator permission.");
                w.script.push_succeed(
                    "# Resumed Plan\nCompleted after permission grant.",
                    "Plan completed after permission resume.",
                );
                Ok(())
            },
        )
        .given(
            "the scripted coding runner can report an expired authentication block and then finish after owner resumption",
            |w, _| {
                w.script
                    .push_blocked_auth("Provider OAuth credentials expired; re-login required.");
                w.script.push_succeed(
                    "# Resumed Plan\nCompleted after re-authentication.",
                    "Plan completed after auth resume.",
                );
                Ok(())
            },
        )
        .when(
            "the worker runs the primary plan task and hits provider quota exhaustion",
            |w, _| {
                let built = w.worker.as_mut().ok_or("worker missing")?;
                let claimed = built
                    .worker
                    .run_once()
                    .map_err(|e| format!("primary run_once failed: {e}"))?;
                ensure(claimed, "primary worker must claim initial task")?;
                Ok(())
            },
        )
        .when("the worker polls again during the active cooldown window", |w, _| {
            // Seed a second probe task pinned to the cooled-down primary model so we
            // prove ProviderCooldown actually withholds primary claims (0 claims).
            let probe_id = Uuid::new_v4();
            let built = w.worker.as_mut().ok_or("worker missing")?;
            let primary_recipe =
                pinned_recipe_for(&built.config, "agy-author", Some(PRIMARY_MODEL), "plan")?;
            {
                let mut db = lock_db(&w.db);
                db.tasks.insert(
                    probe_id.to_string(),
                    json!({
                        "id": probe_id.to_string(),
                        "task_id": probe_id.to_string(),
                        "project_alias": PROJECT,
                        "base_revision": BASE_REV,
                        "mode": "plan",
                        "agent_profile": "agy-author",
                        "pinned_recipe": primary_recipe,
                        "prompt": "Probe task pinned to cooled primary model",
                        "acceptance_criteria": "Must stay withheld",
                        "task_kind": "feature",
                        "status": "queued",
                        "revision": 1,
                    }),
                );
            }
            w.probe_task_id = Some(probe_id);
            // Advance 60s (still well inside the 30m cooldown) and run_once.
            w.clock.advance(60.0);
            let claimed = built
                .worker
                .run_once()
                .map_err(|e| format!("cooldown poll failed: {e}"))?;
            w.withheld_claim_result = Some(claimed);
            Ok(())
        })
        .when(
            "the workflow store approves backup model recovery and the worker polls again",
            |w, _| {
                let store = w.workflow_store();
                let (command, proof) = w.build_route_command_from_db(BACKUP_MODEL)?;
                store
                    .recover_model_route(&command, &proof)
                    .map_err(|e| format!("recover_model_route failed: {e}"))?;
                // Primary worker is still cooled down and must claim nothing.
                let primary = w.worker.as_mut().ok_or("primary worker missing")?;
                let primary_claimed = primary
                    .worker
                    .run_once()
                    .map_err(|e| format!("primary post-route run_once failed: {e}"))?;
                ensure(
                    !primary_claimed,
                    "cooled-down primary worker must not claim backup-routed task",
                )?;
                let backup = w.backup_worker.as_mut().ok_or("backup worker missing")?;
                let claimed = backup
                    .worker
                    .run_once()
                    .map_err(|e| format!("backup run_once failed: {e}"))?;
                ensure(claimed, "backup worker must claim the backup-routed task")?;
                Ok(())
            },
        )
        .when("the worker runs the task and records a permission block", |w, _| {
            let built = w.worker.as_mut().ok_or("worker missing")?;
            let claimed = built
                .worker
                .run_once()
                .map_err(|e| format!("permission block run_once failed: {e}"))?;
            ensure(claimed, "worker must claim initial task")?;
            Ok(())
        })
        .when("the worker runs the task and records an authentication block", |w, _| {
            let built = w.worker.as_mut().ok_or("worker missing")?;
            let claimed = built
                .worker
                .run_once()
                .map_err(|e| format!("auth block run_once failed: {e}"))?;
            ensure(claimed, "worker must claim initial task")?;
            Ok(())
        })
        .when(
            "the workflow store evaluates automatic recovery before owner action",
            |w, _| {
                let store = w.workflow_store();
                let (command, proof) = w.build_route_command_from_db(BACKUP_MODEL)?;
                // Neither backup routing nor quota-wait recovery may fire on permission/auth blocks.
                let route_res = store.recover_model_route(&command, &proof);
                ensure(
                    route_res.is_err(),
                    "automatic backup model recovery must reject non-quota blocked tasks",
                )?;
                let db = lock_db(&w.db);
                w.auto_recovery_actions_before_owner = db.actions.len();
                w.status_before_owner = db.tasks[&w.task_id.to_string()]["status"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                Ok(())
            },
        )
        .when("the owner resumes the blocked task and the worker polls again", |w, _| {
            w.owner_resume()?;
            let built = w.worker.as_mut().ok_or("worker missing")?;
            let claimed = built
                .worker
                .run_once()
                .map_err(|e| format!("post-resume run_once failed: {e}"))?;
            ensure(claimed, "worker must re-claim the owner-resumed task")?;
            Ok(())
        })
        .then(
            "the primary model stays withheld during cooldown with zero extra primary claims",
            |w, _| {
                ensure(
                    w.withheld_claim_result == Some(false),
                    "worker must return Ok(false) while primary model is cooled down",
                )?;
                let probe_id = w.probe_task_id.ok_or("probe task missing")?;
                let db = lock_db(&w.db);
                ensure(
                    db.tasks[&probe_id.to_string()]["status"] == json!("queued"),
                    "probe task on cooled primary model must remain unclaimed",
                )?;
                // Readiness written by CodingWorker::advertise must withhold gemini-primary.
                let advertised_models: Vec<&str> = db
                    .readiness
                    .iter()
                    .flat_map(|r| r["profiles"].as_array().into_iter().flatten())
                    .filter(|p| p["alias"] == json!("agy-author"))
                    .filter_map(|p| p["model"].as_str())
                    .collect();
                ensure(
                    !advertised_models.contains(&PRIMARY_MODEL),
                    format!("primary model should be withheld from readiness, got {advertised_models:?}"),
                )?;
                ensure(
                    advertised_models.contains(&BACKUP_MODEL),
                    format!("backup model should remain advertised, got {advertised_models:?}"),
                )
            },
        )
        .then(
            "the backup model attempt completes to awaiting review under one correlation id",
            |w, _| {
                let primary_inv = w.script.invocations();
                let backup_inv = w.backup_script.invocations();
                ensure(
                    primary_inv.len() == 1 && backup_inv.len() == 1,
                    format!(
                        "expected 1 primary + 1 backup runner invocation, got {} + {}",
                        primary_inv.len(),
                        backup_inv.len()
                    ),
                )?;
                ensure(
                    primary_inv[0].recipe["model"] == json!(PRIMARY_MODEL)
                        && backup_inv[0].recipe["model"] == json!(BACKUP_MODEL),
                    format!(
                        "expected primary then backup model, got {:?} then {:?}",
                        primary_inv[0].recipe["model"], backup_inv[0].recipe["model"]
                    ),
                )?;
                let db = lock_db(&w.db);
                ensure(
                    db.tasks[&w.task_id.to_string()]["status"] == json!("awaiting_review"),
                    "task must reach awaiting_review",
                )?;
                for ev in db.task_events(w.task_id) {
                    ensure(
                        ev["correlation_id"].as_str() == Some(w.correlation_id.as_str()),
                        format!("event {} had mismatched correlation_id", ev["kind"]),
                    )?;
                }
                Ok(())
            },
        )
        .then(
            "the ordered event stream records quota blocked then resumed then awaiting review with zero leaked leases",
            |w, _| {
                let built = w.worker.as_ref().ok_or("worker missing")?;
                let backup = w.backup_worker.as_ref().ok_or("backup worker missing")?;
                ensure(
                    built.workspaces.active_leases() == 0
                        && backup.workspaces.active_leases() == 0,
                    "workspace leases must not leak on primary or backup worker",
                )?;
                let db = lock_db(&w.db);
                let kinds = db.event_kinds(w.task_id);
                ensure(
                    kinds
                        == vec![
                            "queued",
                            "started",
                            "checkpoint",
                            "quota_blocked",
                            "resumed",
                            "checkpoint",
                            "started",
                            "checkpoint",
                            "awaiting_review",
                        ],
                    format!("unexpected quota recovery event stream: {kinds:?}"),
                )
            },
        )
        .then(
            "no automatic recovery action is recorded while the task stays permission blocked",
            |w, _| {
                ensure(
                    w.auto_recovery_actions_before_owner == 0,
                    "permission block must not create automatic recovery actions",
                )?;
                ensure(
                    w.status_before_owner == "blocked_permission",
                    format!(
                        "expected blocked_permission before owner resume, got {}",
                        w.status_before_owner
                    ),
                )
            },
        )
        .then(
            "no automatic recovery action is recorded while the task stays authentication blocked",
            |w, _| {
                ensure(
                    w.auto_recovery_actions_before_owner == 0,
                    "auth block must not create automatic recovery actions",
                )?;
                ensure(
                    w.status_before_owner == "blocked_auth",
                    format!(
                        "expected blocked_auth before owner resume, got {}",
                        w.status_before_owner
                    ),
                )
            },
        )
        .then(
            "the resumed attempt completes to awaiting review under one correlation id",
            |w, _| {
                let db = lock_db(&w.db);
                ensure(
                    db.tasks[&w.task_id.to_string()]["status"] == json!("awaiting_review"),
                    "resumed task must reach awaiting_review",
                )?;
                for ev in db.task_events(w.task_id) {
                    ensure(
                        ev["correlation_id"].as_str() == Some(w.correlation_id.as_str()),
                        format!("event {} had mismatched correlation_id", ev["kind"]),
                    )?;
                }
                Ok(())
            },
        )
        .then(
            "the ordered event stream records blocked permission then resumed then awaiting review with zero leaked leases",
            |w, _| {
                let built = w.worker.as_ref().ok_or("worker missing")?;
                ensure(
                    built.workspaces.active_leases() == 0,
                    "workspace leases must not leak",
                )?;
                let db = lock_db(&w.db);
                let kinds = db.event_kinds(w.task_id);
                ensure(
                    kinds
                        == vec![
                            "queued",
                            "started",
                            "checkpoint",
                            "blocked_permission",
                            "resumed",
                            "started",
                            "checkpoint",
                            "awaiting_review",
                        ],
                    format!("unexpected permission recovery event stream: {kinds:?}"),
                )?;
                let blocked_ev = db
                    .task_events(w.task_id)
                    .into_iter()
                    .find(|e| e["kind"] == json!("blocked_permission"))
                    .ok_or("missing blocked_permission event")?;
                ensure(
                    blocked_ev["cause"] == json!("permission_required"),
                    format!("expected structured cause on blocked_permission, got {blocked_ev}"),
                )
            },
        )
        .then(
            "the ordered event stream records blocked auth then resumed then awaiting review with zero leaked leases",
            |w, _| {
                let built = w.worker.as_ref().ok_or("worker missing")?;
                ensure(
                    built.workspaces.active_leases() == 0,
                    "workspace leases must not leak",
                )?;
                let db = lock_db(&w.db);
                let kinds = db.event_kinds(w.task_id);
                ensure(
                    kinds
                        == vec![
                            "queued",
                            "started",
                            "checkpoint",
                            "blocked_auth",
                            "resumed",
                            "started",
                            "checkpoint",
                            "awaiting_review",
                        ],
                    format!("unexpected auth recovery event stream: {kinds:?}"),
                )?;
                let blocked_ev = db
                    .task_events(w.task_id)
                    .into_iter()
                    .find(|e| e["kind"] == json!("blocked_auth"))
                    .ok_or("missing blocked_auth event")?;
                ensure(
                    blocked_ev["cause"] == json!("auth_expired"),
                    format!("expected structured cause on blocked_auth, got {blocked_ev}"),
                )
            },
        );

    verify(FEATURE, &steps).expect("saga_native_recovery.feature passed");
}
