//! Bindings for features/saga_reconcile.feature: the
//! coordinator's native-deadline recovery pass runs over the
//! shared saga store (tests/saga_harness.rs). A deadline-
//! stopped implement task is re-queued only when a
//! reconciliation receipt witnesses the stop.

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::sha256_canonical;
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

fn ready_row(alias: &str, mode: &str) -> Value {
    json!({"projects": ["homelab"], "profiles": [{
        "alias": alias, "backend": "antigravity",
        "model": "gemini-primary", "modes": [mode]}]})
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

fn ids(index: u128) -> (Uuid, Uuid, Uuid, Uuid) {
    let base = 1000 + index * 10;
    (
        Uuid::from_u128(base),
        Uuid::from_u128(base + 1),
        Uuid::from_u128(base + 2),
        Uuid::from_u128(base + 3),
    )
}

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    seeded: Vec<u128>,
    claim: Option<Result<Option<Value>, WorkError>>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("the saga store is seeded")
    }

    fn seed_task(&mut self, index: u128, with_receipt: bool) {
        let (workflow_id, task_id, attempt_id, receipt_id) = ids(index);
        let snapshot = snapshot();
        let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_implement", &native)
            .expect("the implement recipe resolves");
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows.insert(
            workflow_id.to_string(),
            json!({
                "id": workflow_id.to_string(),
                "workflow_id": workflow_id.to_string(),
                "owner_id": "owner",
                "project_alias": "homelab",
                "root_task_id": task_id.to_string(),
                "phase": "implement",
                "enabled": true,
                "escalation_reason": "",
                "plan_revisions": 0,
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
            }),
        );
        db.tasks.insert(
            task_id.to_string(),
            json!({
                "id": task_id.to_string(),
                "workflow_id": workflow_id.to_string(),
                "root_task_id": task_id.to_string(),
                "project_alias": "homelab",
                "mode": "implement",
                "status": "needs_reconcile",
                "revision": 3,
                "latest_attempt_id": attempt_id.to_string(),
                "plan_decision_id": Uuid::from_u128(5000 + index).to_string(),
                "agent_profile": "agy-author",
                "pinned_recipe": recipe.to_dict(),
                "recipe_digest": recipe.digest,
                "created_at": "2026-11-27T00:00:00+00:00",
                "workflow_required": true,
            }),
        );
        db.attempts.insert(
            attempt_id.to_string(),
            json!({
                "id": attempt_id.to_string(),
                "attempt_id": attempt_id.to_string(),
                "task_id": task_id.to_string(),
                "phase": "stopped",
                "outcome": "needs_reconcile",
                "summary": "The native attempt stopped at its deadline.",
                "reservation_active": false,
                "started_at": "2026-11-27T00:30:00+00:00",
                "deadline_at": "2026-11-27T01:00:00+00:00",
                "finished_at": "2026-11-27T01:00:00+00:00",
                "unit_name": "forge-attempt-deadline.service",
                "pinned_recipe": recipe.to_dict(),
                "recipe_digest": recipe.digest,
                "agent_profile": "agy-author",
            }),
        );
        if with_receipt {
            db.receipts.insert(
                receipt_id.to_string(),
                json!({
                    "id": receipt_id.to_string(),
                    "task_id": task_id.to_string(),
                    "attempt_id": attempt_id.to_string(),
                    "task_revision": 3,
                    "workspace_digest": "ws-digest",
                    "created_at": "2026-11-27T01:05:00+00:00",
                    "stop_proof": {
                        "scope_stopped": true,
                        "source": "systemd",
                        "unit_name": "forge-attempt-deadline.service",
                        "checked_at": "2026-11-27T01:05:00+00:00",
                    },
                }),
            );
        }
        db.readiness = vec![
            ready_row("agy-author", "plan"),
            ready_row("agy-author", "implement"),
            ready_row("codex-reviewer", "review"),
        ];
        self.seeded.push(index);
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
            false,
        )
    }

    fn task_status(&self, index: u128) -> String {
        let (_, task_id, _, _) = ids(index);
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.tasks[&task_id.to_string()]["status"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    fn recoveries(&self) -> Vec<Value> {
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.actions
            .values()
            .filter(|row| {
                row["source_key"]
                    .as_str()
                    .map(|key| key.starts_with("native-deadline-retry:"))
                    .unwrap_or(false)
            })
            .cloned()
            .collect()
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
            "a worker can claim an implement task whose attempt stops at its deadline",
            |w: &mut World, _| {
                w.seed_task(0, false);
                Ok(())
            },
        )
        .given(
            "the stopped attempt can lack a reconciliation receipt",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "a reconciliation receipt can witness the stopped attempt",
            |w: &mut World, _| {
                // Re-seed task 0 with its receipt.
                let db = w.db();
                let (_, task_id, attempt_id, receipt_id) = ids(0);
                let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
                db.receipts.insert(
                    receipt_id.to_string(),
                    json!({
                        "id": receipt_id.to_string(),
                        "task_id": task_id.to_string(),
                        "attempt_id": attempt_id.to_string(),
                        "task_revision": 3,
                        "workspace_digest": "ws-digest",
                        "created_at": "2026-11-27T01:05:00+00:00",
                        "stop_proof": {
                            "scope_stopped": true,
                            "source": "systemd",
                            "unit_name": "forge-attempt-deadline.service",
                            "checked_at": "2026-11-27T01:05:00+00:00",
                        },
                    }),
                );
                Ok(())
            },
        )
        .given(
            "workers can claim six implement tasks whose attempts stop at their deadlines",
            |w: &mut World, _| {
                for index in 0..6 {
                    w.seed_task(index, false);
                }
                Ok(())
            },
        )
        .given(
            "each stopped attempt can hold its own reconciliation receipt",
            |w: &mut World, _| {
                let indexes: Vec<u128> = w.seeded.clone();
                for index in indexes {
                    let (_, task_id, attempt_id, receipt_id) = ids(index);
                    let db = w.db();
                    let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
                    db.receipts.insert(
                        receipt_id.to_string(),
                        json!({
                            "id": receipt_id.to_string(),
                            "task_id": task_id.to_string(),
                            "attempt_id": attempt_id.to_string(),
                            "task_revision": 3,
                            "workspace_digest": "ws-digest",
                            "created_at": "2026-11-27T01:05:00+00:00",
                            "stop_proof": {
                                "scope_stopped": true,
                                "source": "systemd",
                                "unit_name": "forge-attempt-deadline.service",
                                "checked_at": "2026-11-27T01:05:00+00:00",
                            },
                        }),
                    );
                }
                Ok(())
            },
        )
        .when("the coordinator ticks", |w: &mut World, _| {
            let store = w.store();
            w.claim = Some(store.claim("saga-coordinator"));
            Ok(())
        })
        .then("the task stays in needs reconcile", |w: &mut World, _| {
            ensure(
                w.task_status(0) == "needs_reconcile",
                "the task left needs_reconcile without a receipt",
            )
        })
        .then("no recovery is recorded", |w: &mut World, _| {
            ensure(w.recoveries().is_empty(), "a recovery was recorded")
        })
        .then("the task is queued again", |w: &mut World, _| {
            ensure(w.task_status(0) == "queued", "the task was not re-queued")
        })
        .then(
            "the recovery is recorded against the receipt",
            |w: &mut World, _| {
                let recoveries = w.recoveries();
                ensure(recoveries.len() == 1, "the recovery was not recorded once")?;
                let (_, _, attempt_id, receipt_id) = ids(0);
                ensure(
                    recoveries[0]["source_key"]
                        == json!(format!("native-deadline-retry:{attempt_id}")),
                    "the recovery names another attempt",
                )?;
                ensure(
                    recoveries[0]["intent"]["reconciliation_receipt_id"]
                        == json!(receipt_id.to_string()),
                    "the recovery names another receipt",
                )?;
                ensure(
                    recoveries[0]["finish_receipt"]["status"] == json!("native_deadline_retried"),
                    "the recorded finish is not the deadline retry",
                )
            },
        )
        .then("all six tasks are queued again", |w: &mut World, _| {
            for index in 0..6 {
                ensure(
                    w.task_status(index) == "queued",
                    format!("task {index} was not re-queued"),
                )?;
            }
            Ok(())
        })
        .then(
            "six recoveries are recorded, one per receipt",
            |w: &mut World, _| {
                let recoveries = w.recoveries();
                ensure(
                    recoveries.len() == 6,
                    "the recoveries were not all recorded",
                )?;
                let mut receipts: Vec<String> = recoveries
                    .iter()
                    .map(|row| {
                        row["intent"]["reconciliation_receipt_id"]
                            .as_str()
                            .unwrap_or("")
                            .to_string()
                    })
                    .collect();
                receipts.sort();
                receipts.dedup();
                ensure(receipts.len() == 6, "two recoveries share one receipt")
            },
        )
        .then("no task is lost or duplicated", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(db.tasks.len() == 6, "the task set changed size")
        })
}

#[test]
fn saga_reconcile_feature() {
    let report = verify(include_str!("../features/saga_reconcile.feature"), &steps())
        .unwrap_or_else(|errors| panic!("saga_reconcile.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 3);
}
