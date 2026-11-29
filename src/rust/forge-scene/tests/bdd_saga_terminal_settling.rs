//! Bindings for features/saga_terminal_settling.feature: the
//! coordinator's recovery pass settles terminal transitions
//! over the shared saga store (tests/saga_harness.rs) — an
//! escalation or a workflow cancellation closes the
//! workflow's open retry events in the same transition.

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::sha256_canonical;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::retry_events::RetryScope;
use forge_work::work_error::WorkError;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{CoordinatorConfig, WorkflowDecisionPort, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use forge_work::workflow_tx::WorkflowTxFactory;
use serde_json::{json, Value};
use uuid::Uuid;

#[path = "saga_harness.rs"]
mod saga_harness;
use saga_harness::{shared_db, SharedDb};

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

fn workflow_id() -> Uuid {
    Uuid::from_u128(401)
}
fn task_id() -> Uuid {
    Uuid::from_u128(402)
}
fn event_id() -> Uuid {
    Uuid::from_u128(403)
}

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    claim: Option<Result<Option<Value>, WorkError>>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("the saga store is seeded")
    }

    fn seed(&self, task_status: &str) {
        let snapshot = snapshot();
        let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_implement", &native_matcher)
            .expect("the implement recipe resolves");
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows.insert(
            workflow_id().to_string(),
            json!({
                "id": workflow_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "owner_id": "owner",
                "project_alias": "homelab",
                "root_task_id": task_id().to_string(),
                "phase": "implement",
                "enabled": true,
                "escalation_reason": "",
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
                "mode": "implement",
                "status": task_status,
                "revision": 3,
                "latest_attempt_id": Uuid::from_u128(404).to_string(),
                "agent_profile": "agy-author",
                "pinned_recipe": recipe.to_dict(),
                "recipe_digest": recipe.digest,
                "created_at": "2026-11-27T00:00:00+00:00",
                "workflow_required": true,
            }),
        );
        db.retry_events.insert(
            event_id().to_string(),
            json!({
                "id": event_id().to_string(),
                "event_id": event_id().to_string(),
                "owner_id": "owner",
                "project_alias": "homelab",
                "scope_kind": "native_workflow",
                "scope_id": workflow_id().to_string(),
                "kind": "native_deadline",
                "source_id": task_id().to_string(),
                "digest": "d".repeat(64),
                "phase_id": "implement",
                "used": 1,
                "limit": 20,
                "status": "open",
            }),
        );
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
            Box::new(native_matcher),
            true,
        )
    }

    fn workflow_row(&self) -> Value {
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows[&workflow_id().to_string()].clone()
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
            "a workflow can hold a failed task with an open retry event",
            |w: &mut World, _| {
                w.seed("failed");
                Ok(())
            },
        )
        .given(
            "a workflow can hold a cancelled root task with an open retry event",
            |w: &mut World, _| {
                w.seed("cancelled");
                Ok(())
            },
        )
        .when("the coordinator ticks", |w: &mut World, _| {
            let store = w.store();
            w.claim = Some(store.claim("saga-coordinator"));
            Ok(())
        })
        .then("the open retry event is closed", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let event = &db.retry_events[&event_id().to_string()];
            ensure(
                event["status"] == json!("resolved"),
                format!("the retry event was {}", event["status"]),
            )
        })
        .then(
            "the workflow shows escalated with its reason",
            |w: &mut World, _| {
                let workflow = w.workflow_row();
                ensure(
                    workflow["phase"] == json!("escalated")
                        && workflow["escalation_reason"] == json!("Agent stopped: failed"),
                    "the workflow does not show the escalation",
                )
            },
        )
        .then(
            "the read model shows the task as cancelled",
            |w: &mut World, _| {
                let workflow = w.workflow_row();
                ensure(
                    workflow["phase"] == json!("cancelled"),
                    "the workflow does not show cancelled",
                )?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                ensure(
                    db.tasks[&task_id().to_string()]["status"] == json!("cancelled"),
                    "the task does not show cancelled",
                )
            },
        )
        .then(
            "no projection shows the task in progress",
            |w: &mut World, _| {
                let factory = saga_harness::SagaTxFactory { db: w.db() };
                let scope = RetryScope::new("owner", "homelab", "native_workflow", workflow_id())
                    .map_err(|error| error.to_string())?;
                let projected = factory
                    .run(true, &mut |tx| {
                        tx.project(&scope).map(|open| json!(open.is_some()))
                    })
                    .map_err(|error| error.to_string())?;
                ensure(projected == json!(false), "an open projection remains")
            },
        )
}

#[test]
fn saga_terminal_settling_feature() {
    let report = verify(
        include_str!("../features/saga_terminal_settling.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_terminal_settling.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
