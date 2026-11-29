//! Bindings for features/saga_plan_revise.feature: the Plan
//! transition over the shared saga store
//! (tests/saga_harness.rs), driven the way the native
//! services drive it — a bound delegated authority minted
//! from the review rows, inside one transaction.

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::decision_requests::PlanDecideRequest;
use forge_work::execution_policy::sha256_canonical;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_error::WorkError;
use forge_work::work_requests::PlanDecision;
use forge_work::workflow::BoundDelegatedAuthority;
use forge_work::workflow_transition::WorkflowTransition;
use forge_work::workflow_tx::WorkflowTxFactory;
use serde_json::{json, Value};
use uuid::Uuid;

#[path = "saga_harness.rs"]
mod saga_harness;
use saga_harness::{shared_db, SagaTxFactory, SharedDb};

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

fn workflow_id() -> Uuid {
    Uuid::from_u128(501)
}
fn task_id() -> Uuid {
    Uuid::from_u128(502)
}
fn attempt_id() -> Uuid {
    Uuid::from_u128(503)
}
fn review_id() -> Uuid {
    Uuid::from_u128(504)
}
fn action_id() -> Uuid {
    Uuid::from_u128(505)
}
const PLAN_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    events_before: usize,
    decide: Option<Result<Value, WorkError>>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("the saga store is seeded")
    }

    fn seed(&mut self) {
        let snapshot = snapshot();
        let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_plan", &native_matcher)
            .expect("the plan recipe resolves");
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
                "phase": "plan",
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
                "mode": "plan",
                "status": "awaiting_review",
                "revision": 3,
                "latest_attempt_id": attempt_id().to_string(),
                "agent_profile": "agy-author",
                "pinned_recipe": recipe.to_dict(),
                "recipe_digest": recipe.digest,
                "prompt": "Plan the saga work.",
                "acceptance_criteria": "The plan covers the saga.",
                "base_revision": "base-1",
                "created_at": "2026-11-27T00:00:00+00:00",
                "workflow_required": true,
            }),
        );
        db.attempts.insert(
            attempt_id().to_string(),
            json!({
                "id": attempt_id().to_string(),
                "attempt_id": attempt_id().to_string(),
                "task_id": task_id().to_string(),
                "phase": "finished",
                "content": "The plan document.",
                "result_sha256": PLAN_SHA,
            }),
        );
        db.workflow_reviews.insert(
            review_id().to_string(),
            json!({
                "id": review_id().to_string(),
                "workflow_review_id": review_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "source_task_id": task_id().to_string(),
                "source_attempt_id": attempt_id().to_string(),
                "source_revision": 3,
                "source_result_sha256": PLAN_SHA,
                "target_kind": "plan",
                "status": "awaiting_decision",
            }),
        );
        db.actions.insert(
            action_id().to_string(),
            json!({
                "id": action_id().to_string(),
                "action_id": action_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "workflow_review_id": review_id().to_string(),
                "kind": "decide",
                "status": "leased",
                "lease_token": "plan-decide-token",
                "lease_expires_at": "2026-11-27T03:00:00+00:00",
                "leased_by": "saga-owner",
            }),
        );
        self.events_before = db.events.len();
    }

    fn decide(&mut self, expected_revision: i64, decision: PlanDecision) {
        let snapshot = snapshot();
        let entry = if decision == PlanDecision::Resume {
            "author_implement"
        } else {
            "author_plan"
        };
        let recipe = PinnedRecipe::from_snapshot(&snapshot, entry, &native_matcher)
            .expect("the decision recipe resolves");
        let factory = SagaTxFactory { db: self.db() };
        let actor = Actor::new(ActorKind::Operator, "owner");
        let result = factory.run(false, &mut |tx| {
            let workflow = tx
                .workflow(workflow_id(), true)?
                .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
            let review = tx
                .workflow_review(review_id(), true)?
                .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
            let action = tx
                .action(action_id(), true)?
                .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
            let verdict = json!({"decision": decision.as_str(), "source_result_sha256": PLAN_SHA});
            let authority = BoundDelegatedAuthority::new(tx, &workflow, &action, &review, &verdict);
            let request = PlanDecideRequest {
                project_alias: "homelab".to_string(),
                task_id: task_id(),
                expected_revision,
                plan_attempt_id: attempt_id(),
                plan_sha256: PLAN_SHA.to_string(),
                decision,
                agent_profile: "agy-author".to_string(),
                idempotency_key: format!("peer-{}", review_id()),
                note: "Decided in the saga binding.".to_string(),
                recipe_digest: recipe.digest.clone(),
                auto_repair: true,
                actor: actor.clone(),
                cause: None,
            };
            tx.transition(WorkflowTransition::Plan {
                request: &request,
                recipe: &recipe,
                authority: &authority,
            })
        });
        self.decide = Some(result);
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
            "the worker can complete a plan task that awaits decision",
            |w: &mut World, _| {
                w.seed();
                Ok(())
            },
        )
        .when(
            "the owner revises the plan with a stale expected revision",
            |w: &mut World, _| {
                w.decide(2, PlanDecision::Revise);
                Ok(())
            },
        )
        .when(
            "the owner revises the plan with the current revision",
            |w: &mut World, _| {
                w.decide(3, PlanDecision::Revise);
                Ok(())
            },
        )
        .when(
            "the owner resumes the plan with the current revision",
            |w: &mut World, _| {
                w.decide(3, PlanDecision::Resume);
                Ok(())
            },
        )
        .then(
            "the decision is rejected as a conflict",
            |w: &mut World, _| match w.decide.as_ref().expect("the decision ran") {
                Err(WorkError::Rejected { status, code }) => ensure(
                    *status == 409 && code == "revision_conflict",
                    format!("rejection was {status} {code}"),
                ),
                other => Err(format!("the decision was not rejected: {other:?}")),
            },
        )
        .then(
            "the event stream gains no new events",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                ensure(
                    db.events.len() == w.events_before,
                    "the rejected decision recorded events",
                )?;
                ensure(
                    db.plan_decisions.is_empty(),
                    "the rejected decision was recorded",
                )?;
                ensure(
                    db.tasks[&task_id().to_string()]["status"] == json!("awaiting_review"),
                    "the rejected decision mutated the task",
                )
            },
        )
        .then("the decision is recorded as revise", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(
                db.plan_decisions
                    .values()
                    .any(|row| row["decision"] == json!("revise")),
                "no revise decision was recorded",
            )
        })
        .then("the decision is recorded as resume", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(
                db.plan_decisions
                    .values()
                    .any(|row| row["decision"] == json!("resume")),
                "no resume decision was recorded",
            )
        })
        .then(
            "a new plan task is queued in the same lineage",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let next = db.tasks.values().find(|row| {
                    row["parent_task_id"] == json!(task_id().to_string())
                        && row["mode"] == json!("plan")
                });
                let next = next.ok_or("no follow-up plan task exists")?;
                ensure(
                    next["status"] == json!("queued")
                        && next["root_task_id"] == json!(task_id().to_string()),
                    "the follow-up plan task is not queued in the lineage",
                )?;
                ensure(
                    db.event_kinds(
                        Uuid::parse_str(next["id"].as_str().unwrap_or("")).unwrap_or_default(),
                    )
                    .contains(&"queued".to_string()),
                    "the follow-up plan task has no queued event",
                )
            },
        )
        .then("the decided plan task is completed", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(
                db.tasks[&task_id().to_string()]["status"] == json!("completed"),
                "the decided task did not complete",
            )
        })
        .then(
            "an implementation task is queued against the decision",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let decision_id = db
                    .plan_decisions
                    .values()
                    .next()
                    .map(|row| row["decision_id"].as_str().unwrap_or("").to_string())
                    .ok_or("no decision recorded")?;
                let next = db.tasks.values().find(|row| {
                    row["parent_task_id"] == json!(task_id().to_string())
                        && row["mode"] == json!("implement")
                });
                let next = next.ok_or("no implementation task exists")?;
                ensure(
                    next["status"] == json!("queued")
                        && next["scope_plan_decision_id"] == json!(decision_id),
                    "the implementation is not queued against the decision",
                )
            },
        )
}

#[test]
fn saga_plan_revise_feature() {
    let report = verify(
        include_str!("../features/saga_plan_revise.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_plan_revise.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 3);
}
