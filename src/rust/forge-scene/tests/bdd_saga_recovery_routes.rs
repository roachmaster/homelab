//! Bindings for features/saga_recovery_routes.feature: the
//! model-route and quota-wait recovery services run over the
//! shared saga store (tests/saga_harness.rs), so the recorded
//! route and wait actions land in the same store the
//! assertions read.

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::{sha256_canonical, ModelRoute, ModelRouteEvidence};
use forge_work::model_route::{NoAuthorHandoff, QuotaProofPort};
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_error::WorkError;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{CoordinatorConfig, WorkflowDecisionPort, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use serde_json::{json, Value};
use uuid::Uuid;

#[path = "saga_harness.rs"]
mod saga_harness;
use saga_harness::{shared_db, SharedDb};

fn native(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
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

const QUOTA_SUMMARY: &str = "Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=none error=aeb6f801f8121cdd783d2841b96c3610c227d73b066c2c0c1ed45b9230c4ee80]";

fn ready_row_m(alias: &str, model: &str, mode: &str) -> Value {
    json!({"projects": ["homelab"], "profiles": [{
        "alias": alias, "backend": "antigravity",
        "model": model, "modes": [mode]}]})
}

fn ready_row(alias: &str, mode: &str) -> Value {
    ready_row_m(alias, "gemini-primary", mode)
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
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = agy_recipe(mode, "gemini-primary");
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, native_matcher).ok()
    }

    fn resolve_backup(
        &self,
        _alias: &str,
        mode: &str,
        model: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = agy_recipe(mode, model);
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, native_matcher).ok()
    }

    fn resolve_handoff(
        &self,
        alias: &str,
        mode: &str,
        native_matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<(String, PinnedRecipe)> {
        let recipe = agy_recipe(mode, "gemini-primary");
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

fn workflow_id() -> Uuid {
    Uuid::from_u128(101)
}
fn task_id() -> Uuid {
    Uuid::from_u128(102)
}
fn attempt_id() -> Uuid {
    Uuid::from_u128(103)
}
fn receipt_id() -> Uuid {
    Uuid::from_u128(104)
}

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    result: Option<Result<Value, WorkError>>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("the saga store is seeded")
    }

    fn seed_quota(&self, backup_readiness: bool) {
        let db = self.db();
        let snapshot = snapshot();
        let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_plan", &native)
            .expect("the author plan recipe resolves");
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows.insert(
            workflow_id().to_string(),
            json!({
                "id": workflow_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "owner_id": "owner",
                "project_alias": "homelab",
                "root_task_id": task_id().to_string(),
                "phase": "plan",
                "enabled": true,
                "plan_revisions": 0,
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
            }),
        );
        db.tasks.insert(
            task_id().to_string(),
            json!({
                "id": task_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "root_task_id": task_id().to_string(),
                "project_alias": "homelab",
                "mode": "plan",
                "status": "quota_blocked",
                "revision": 3,
                "latest_attempt_id": attempt_id().to_string(),
                "agent_profile": "agy-author",
                "pinned_recipe": recipe.to_dict(),
                "recipe_digest": recipe.digest,
                "created_at": "2026-11-27T00:00:00+00:00",
                "workflow_required": true,
            }),
        );
        db.attempts.insert(
            attempt_id().to_string(),
            json!({
                "id": attempt_id().to_string(),
                "task_id": task_id().to_string(),
                "phase": "stopped",
                "outcome": "quota_blocked",
                "summary": QUOTA_SUMMARY,
                "reservation_active": false,
                "started_at": "2026-11-27T00:30:00+00:00",
                "finished_at": "2026-11-27T01:00:00+00:00",
                "published_at": "2026-11-27T01:00:00+00:00",
                "unit_name": "forge-attempt-pin.service",
                "pinned_recipe": recipe.to_dict(),
                "recipe_digest": recipe.digest,
                "agent_profile": "agy-author",
            }),
        );
        db.receipts.insert(
            receipt_id().to_string(),
            json!({
                "id": receipt_id().to_string(),
                "task_id": task_id().to_string(),
                "attempt_id": attempt_id().to_string(),
                "task_revision": 3,
                "stop_proof": {
                    "scope_stopped": true,
                    "source": "systemd",
                    "unit_name": "forge-attempt-pin.service",
                    "checked_at": "2026-11-27T01:05:00+00:00",
                },
            }),
        );
        db.readiness = if backup_readiness {
            vec![
                ready_row_m("agy-author", "gemini-backup", "plan"),
                ready_row_m("agy-author", "gemini-backup", "implement"),
                ready_row("codex-reviewer", "review"),
            ]
        } else {
            vec![ready_row("agy-author", "plan")]
        };
    }

    fn store(&self) -> WorkflowStore {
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
            Box::new(saga_harness::SagaTxFactory { db: self.db() }),
            Box::new(SagaDecisions),
            Box::new(native),
            true,
        )
    }

    fn route_command(&self) -> (ModelRoute, RouteProof) {
        let snapshot = snapshot();
        let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_plan", &native)
            .expect("the author plan recipe resolves");
        let command = ModelRoute::new(
            "homelab",
            task_id(),
            attempt_id(),
            3,
            receipt_id(),
            "gemini-backup",
            "route-key-1",
            "quota hit",
        )
        .expect("the route command is valid");
        let proof = RouteProof {
            evidence: ModelRouteEvidence {
                task_id: task_id(),
                attempt_id: attempt_id(),
                source_revision: 3,
                recipe_digest: recipe.digest.clone(),
                model: "gemini-backup".to_string(),
                source_config_sha256: "f".repeat(64),
                error_sha256: "aeb6f801f8121cdd783d2841b96c3610c227d73b066c2c0c1ed45b9230c4ee80"
                    .to_string(),
                audit_sha256: "9".repeat(64),
            },
        };
        (command, proof)
    }

    fn recover_route(&mut self) -> Result<(), String> {
        let store = self.store();
        let (command, proof) = self.route_command();
        self.result = Some(store.recover_model_route(&command, &proof));
        Ok(())
    }

    fn check_wait(&mut self) -> Result<(), String> {
        let store = self.store();
        let command = ModelRoute::new(
            "homelab",
            task_id(),
            attempt_id(),
            3,
            receipt_id(),
            "gemini-primary",
            "wait-key-1",
            "quota hit",
        )
        .map_err(|error| error.to_string())?;
        self.result = Some(store.wait_or_resume_model_route(&command, false, &NoAuthorHandoff));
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
            "the primary worker profile can fail with a quota error",
            |w: &mut World, _| {
                // Backup readiness serves the route scenarios; the
                // wait scenario re-seeds below through its When.
                w.seed_quota(true);
                Ok(())
            },
        )
        .given(
            "a route can already be recorded for the task",
            |w: &mut World, _| {
                let db = w.db();
                let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
                let action_id = Uuid::from_u128(900);
                db.actions.insert(
                    action_id.to_string(),
                    json!({
                        "id": action_id.to_string(),
                        "workflow_id": workflow_id().to_string(),
                        "project_alias": "homelab",
                        "kind": "decide",
                        "status": "completed",
                        "source_key": format!("provider-model-route:{}", Uuid::from_u128(999)),
                        "created_at": "2026-11-27T01:10:00+00:00",
                    }),
                );
                Ok(())
            },
        )
        .when(
            "the coordinator recovers the model route",
            |w: &mut World, _| w.recover_route(),
        )
        .when("the quota wait is checked", |w: &mut World, _| {
            // The wait judges the primary profile only.
            w.seed_quota(false);
            w.check_wait()
        })
        .then("the task is resumed", |w: &mut World, _| {
            let result = w.result.as_ref().ok_or("no result")?;
            match result {
                Ok(receipt) => {
                    ensure(
                        receipt == &json!({"status": "resumed", "task_id": task_id().to_string()}),
                        format!("receipt was {receipt}"),
                    )?;
                    let db = w.db();
                    let db = db.lock().unwrap_or_else(|p| p.into_inner());
                    let task = db
                        .tasks
                        .get(&task_id().to_string())
                        .ok_or("task row missing after resume")?;
                    ensure(
                        task["status"] == json!("queued"),
                        format!("expected task status queued, got {}", task["status"]),
                    )?;
                    ensure(
                        task["revision"] == json!(4),
                        format!("expected revision 4, got {}", task["revision"]),
                    )?;
                    ensure(
                        db.event_kinds(task_id()).iter().any(|k| k == "resumed"),
                        "expected resumed event in stream",
                    )
                }
                Err(error) => Err(format!("the recovery failed: {error}")),
            }
        })
        .then("the route to the backup is recorded", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let routes: Vec<&Value> = db
                .actions
                .values()
                .filter(|row| row["finish_receipt"]["status"] == json!("provider_model_routed"))
                .collect();
            ensure(routes.len() == 1, "the route was not recorded")?;
            ensure(
                routes[0]["intent"]["model"] == json!("gemini-backup"),
                "the recorded route names another model",
            )
        })
        .then("the route is refused", |w: &mut World, _| {
            let result = w.result.as_ref().ok_or("no result")?;
            match result {
                Err(WorkError::Rejected { code, .. }) => {
                    ensure(code == "not_reviewable", format!("refusal was {code}"))
                }
                other => Err(format!("the route was not refused: {other:?}")),
            }
        })
        .then("no second route is recorded", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(db.actions.len() == 1, "a second route was recorded")
        })
        .then("the task waits for its allowance", |w: &mut World, _| {
            let result = w.result.as_ref().ok_or("no result")?;
            ensure(
                matches!(result, Ok(Value::Null)),
                "the wait did not return without resuming",
            )
        })
        .then("the wait is recorded exactly once", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let waits: Vec<&Value> = db
                .actions
                .values()
                .filter(|row| {
                    row["source_key"]
                        .as_str()
                        .map(|key| key.starts_with("provider-quota-wait:"))
                        .unwrap_or(false)
                })
                .collect();
            ensure(waits.len() == 1, "the wait was not recorded exactly once")?;
            ensure(
                db.actions.len() == 1,
                "a resume was recorded during the wait",
            )
        })
}

#[test]
fn saga_recovery_routes_feature() {
    let report = verify(
        include_str!("../features/saga_recovery_routes.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_recovery_routes.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 3);
}
