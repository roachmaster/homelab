use super::saga_harness::{lock_db, shared_db, SagaDb};
use super::{impl_task_id, plan_task_id, workflow_id, World as ReviewRounds};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::execution_policy::sha256_canonical;
use forge_work::work_error::WorkError;
use serde_json::{json, Value};
use uuid::Uuid;

const PROJECT: &str = "homelab";
const REVISION: i64 = 3;
const RETRY_LIMIT: i64 = 2;
const KEY: &str = "recover-checks";

fn repair_policy() -> Value {
    json!({"max_infrastructure_retries": RETRY_LIMIT})
}

#[derive(Clone, Copy)]
enum Failure {
    LinkedBase,
    WorkspaceBusy,
    HistoricalBusy,
}

impl Failure {
    fn reason(self) -> &'static str {
        match self {
            Self::LinkedBase => "publication_command_failed",
            Self::WorkspaceBusy => "workspace_busy",
            Self::HistoricalBusy => "review_unavailable",
        }
    }

    fn infrastructure_retries(self) -> i64 {
        match self {
            Self::LinkedBase => RETRY_LIMIT - 1,
            Self::WorkspaceBusy | Self::HistoricalBusy => RETRY_LIMIT,
        }
    }
}

struct Handoff {
    failure: Failure,
    review_id: Uuid,
    parent_review_id: Uuid,
    attempt_id: String,
    old_receipt_id: Uuid,
    next_receipt_id: Uuid,
}

#[derive(Default)]
struct World {
    rounds: ReviewRounds,
    handoff: Option<Handoff>,
    before: Option<SagaDb>,
    result: Option<Result<Value, WorkError>>,
    replay: Option<Result<Value, WorkError>>,
}

impl World {
    fn seed(&mut self, failure: Failure) {
        self.rounds.db = Some(shared_db());
        self.rounds.seed_workflow();
        let db = self.rounds.db();
        let mut db = lock_db(&db);
        let workflow_review_id = self.rounds.workflow_review.unwrap().to_string();
        let pending = db.workflow_reviews.remove(&workflow_review_id).unwrap();
        db.actions.clear();
        let review_id = Uuid::parse_str(pending["source_review_id"].as_str().unwrap()).unwrap();
        let attempt_id = pending["source_attempt_id"].as_str().unwrap().to_owned();
        let parent_review_id = Uuid::new_v4();
        let old_receipt_id = Uuid::new_v4();
        let next_receipt_id = Uuid::new_v4();
        let workspace = "e".repeat(64);
        let base = "b".repeat(40);
        let unit = "forge-preparation-fixture.service";

        let workflow = db.workflows.get_mut(&workflow_id().to_string()).unwrap();
        workflow["phase"] = json!("escalated");
        workflow["enabled"] = json!(false);
        workflow["escalation_reason"] = json!(failure.reason());
        workflow["snapshot"]["repair_policy"] = repair_policy();
        let snapshot = workflow["snapshot"].as_object_mut().unwrap();
        snapshot.remove("policy_digest");
        let policy_digest = sha256_canonical(&workflow["snapshot"]);
        workflow["snapshot"]["policy_digest"] = json!(policy_digest);
        workflow["policy_digest"] = json!(policy_digest);

        let task = db.tasks.get_mut(&impl_task_id().to_string()).unwrap();
        task["owner_id"] = json!("owner");
        task["base_revision"] = json!(base);
        task["repair_candidate_commit"] = json!(base);
        task["repair_source_review_id"] = json!(parent_review_id.to_string());
        let task = task.clone();
        let attempt = db.attempts.get_mut(&attempt_id).unwrap();
        attempt["phase"] = json!("stopped");
        attempt["reservation_active"] = json!(false);
        attempt["lease_expires_at"] = Value::Null;
        attempt["published_at"] = json!("2026-11-27T02:00:00+00:00");
        attempt["recipe_digest"] = task["recipe_digest"].clone();
        attempt["pinned_recipe"] = task["pinned_recipe"].clone();
        attempt["unit_name"] = json!(unit);
        let parent_result = attempt["result_sha256"].clone();

        let mut verification = json!({
            "checks_passed": false, "checks": [], "cleanup_confirmed": true,
        });
        if matches!(failure, Failure::WorkspaceBusy) {
            verification["failure_stage"] = json!("snapshot");
            verification["exception_type"] = json!("WorkspaceBusyError");
        }
        db.reviews.insert(review_id.to_string(), json!({
            "review_id": review_id.to_string(), "owner_id": "owner",
            "project_alias": PROJECT, "task_id": task["id"], "attempt_id": attempt_id,
            "base_revision": base, "plan_decision_id": task["plan_decision_id"],
            "scope_plan_decision_id": task["scope_plan_decision_id"],
            "phase": "local", "status": "handoff", "reason": failure.reason(),
            "source_revision": REVISION, "round": 2, "review_no": 2, "stagnant_rounds": 1,
            "infrastructure_retries": failure.infrastructure_retries(),
            "candidate_commit": null, "workspace_digest": workspace,
            "parent_result_sha256": parent_result, "owner_decision": "approved",
            "reconciliation_receipt_id": old_receipt_id.to_string(),
            "updated_at": "2026-11-27T03:00:00+00:00", "verification": verification,
            "finish_token": Uuid::new_v4().to_string(), "findings": [],
            "verified_finding_ids": [],
            "finish_receipt": {"review_id": review_id.to_string(), "status": "handoff",
                "outcome": {"reason": failure.reason(), "candidate_commit": null, "verification": verification}},
        }));
        db.reviews.insert(
            parent_review_id.to_string(),
            json!({
                "review_id": parent_review_id.to_string(), "owner_id": "owner",
                "project_alias": PROJECT, "task_id": plan_task_id().to_string(),
                "candidate_commit": base, "review_no": 1,
            }),
        );
        for (id, created_at) in [
            (old_receipt_id, "2026-11-27T02:00:00+00:00"),
            (next_receipt_id, "2026-11-27T04:00:00+00:00"),
        ] {
            db.receipts.insert(
                id.to_string(),
                json!({
                    "id": id.to_string(), "task_id": task["id"], "attempt_id": attempt_id,
                    "task_revision": REVISION, "created_at": created_at,
                    "workspace_digest": workspace,
                    "stop_proof": {"scope_stopped": true, "source": "systemd", "unit_name": unit},
                }),
            );
        }
        db.readiness = vec![json!({"projects": [PROJECT], "profiles": [
            {"alias": "agy-author", "backend": "antigravity", "model": "gemini-primary", "modes": ["implement"]},
            {"alias": "codex-reviewer", "backend": "antigravity", "model": "gemini-primary", "modes": ["review"]},
        ]})];
        self.handoff = Some(Handoff {
            failure,
            review_id,
            parent_review_id,
            attempt_id,
            old_receipt_id,
            next_receipt_id,
        });
    }

    fn handoff(&self) -> &Handoff {
        self.handoff.as_ref().unwrap()
    }

    fn before(&self) -> &SagaDb {
        self.before.as_ref().unwrap()
    }

    fn snapshot(&mut self) {
        self.before = Some(lock_db(&self.rounds.db()).clone());
    }

    fn recover(&self) -> Result<Value, WorkError> {
        let current = self.handoff();
        let store = self.rounds.store_with_repair_policy(repair_policy());
        match current.failure {
            Failure::LinkedBase => store.retry_preparation(
                PROJECT,
                impl_task_id(),
                REVISION,
                current.review_id,
                current.old_receipt_id,
                KEY,
            ),
            Failure::WorkspaceBusy | Failure::HistoricalBusy => store.defer_source_readiness(
                PROJECT,
                impl_task_id(),
                REVISION,
                current.review_id,
                current.next_receipt_id,
                KEY,
            ),
        }
    }

    fn alter_and_recover(&mut self, condition: &str) -> Result<(), String> {
        {
            let db = self.rounds.db();
            let mut db = lock_db(&db);
            let handoff = self.handoff();
            let review = handoff.review_id.to_string();
            let receipt = handoff.next_receipt_id.to_string();
            match condition {
                "a broken parent candidate" => {
                    db.reviews
                        .get_mut(&handoff.parent_review_id.to_string())
                        .unwrap()["candidate_commit"] = json!("c".repeat(40));
                }
                "a newer review" => {
                    let mut newer = db.reviews[&review].clone();
                    let id = Uuid::new_v4().to_string();
                    newer["review_id"] = json!(id);
                    newer["review_no"] = json!(3);
                    db.reviews.insert(id, newer);
                }
                "an older reconciliation receipt" => {
                    db.receipts.get_mut(&receipt).unwrap()["created_at"] =
                        json!("2026-11-27T02:30:00+00:00");
                }
                "an unrelated workspace receipt" => {
                    db.receipts.get_mut(&receipt).unwrap()["workspace_digest"] =
                        json!("d".repeat(64));
                }
                "a different failure class" => {
                    db.reviews.get_mut(&review).unwrap()["finish_receipt"]["outcome"]
                        ["verification"]["exception_type"] = json!("PreparationError");
                }
                "a spent delivery allowance" => {
                    db.actions.insert(
                        Uuid::new_v4().to_string(),
                        json!({
                            "workflow_id": workflow_id().to_string(), "kind": "decide",
                            "source_key": format!("source-readiness-delivery:{}", Uuid::new_v4()),
                            "status": "completed",
                        }),
                    );
                }
                "an unavailable reviewer" => {
                    db.readiness[0]["profiles"].as_array_mut().unwrap().pop();
                }
                _ => return Err(format!("unrecognized fixture condition {condition}")),
            }
        }
        self.snapshot();
        self.result = Some(self.recover());
        Ok(())
    }

    fn receipt(&self) -> Result<&Value, String> {
        let actual = self
            .result
            .as_ref()
            .unwrap()
            .as_ref()
            .map_err(ToString::to_string)?;
        let replay = self
            .replay
            .as_ref()
            .unwrap()
            .as_ref()
            .map_err(ToString::to_string)?;
        assert_eq!(actual, replay);
        Ok(actual)
    }

    fn assert_successor(&self, spends_retry: bool) -> Result<(), String> {
        let receipt = self.receipt()?;
        let before = self.before();
        let handoff = self.handoff();
        let db = self.rounds.db();
        let db = lock_db(&db);
        let successor_id = receipt["review_id"].as_str().unwrap();
        let original_id = handoff.review_id.to_string();
        let successor = &db.reviews[successor_id];
        let revision = if spends_retry { REVISION + 1 } else { REVISION };
        let proof_id = if spends_retry {
            handoff.old_receipt_id
        } else {
            handoff.next_receipt_id
        };
        assert_eq!(db.reviews.len(), before.reviews.len() + 1);
        assert_ne!(successor_id, original_id);
        assert_eq!(successor["status"], "pending");
        assert_eq!(successor["previous_review_id"], original_id);
        assert_eq!(successor["source_revision"], revision);
        assert_eq!(successor["review_no"], 3);
        assert_eq!(successor["infrastructure_retries"], RETRY_LIMIT);
        assert_eq!(successor["stagnant_rounds"], 1);
        assert_eq!(successor["round"], 2);
        assert_eq!(successor["attempt_id"], handoff.attempt_id);
        assert_eq!(successor["reconciliation_receipt_id"], proof_id.to_string());
        assert_eq!(db.tasks[&impl_task_id().to_string()]["revision"], revision);
        assert_eq!(db.workflows[&workflow_id().to_string()]["phase"], "checks");
        assert_eq!(db.workflows[&workflow_id().to_string()]["enabled"], true);
        assert_eq!(db.job_notifications, before.job_notifications + 1);
        assert_eq!(db.event_kinds(impl_task_id()), ["checkpoint"]);
        if spends_retry {
            assert_eq!(db.actions, before.actions);
            assert_eq!(db.control_receipts.len(), before.control_receipts.len() + 1);
        } else {
            assert_eq!(receipt["status"], "source_readiness_delivered");
            assert_eq!(receipt["delivery_count"], 1);
            assert_eq!(receipt["infrastructure_retries"], RETRY_LIMIT);
            assert_eq!(db.tasks, before.tasks);
            assert_eq!(db.control_receipts, before.control_receipts);
            assert_eq!(db.actions.len(), before.actions.len() + 1);
            let action = db.actions.values().next().unwrap();
            assert_eq!(action["finish_receipt"]["receipt"], *receipt);
            assert!(successor["verification"].get("failure_stage").is_none());
            assert!(successor["verification"].get("exception_type").is_none());
        }
        Ok(())
    }

    fn assert_historical(&self) -> Result<(), String> {
        let db = self.rounds.db();
        let db = lock_db(&db);
        let before = self.before();
        let id = self.handoff().review_id.to_string();
        ensure(
            db.reviews[&id] == before.reviews[&id]
                && db.attempts == before.attempts
                && db.receipts == before.receipts
                && db.budgets == before.budgets,
            "recovery must preserve stopped attempts, proofs, counters and historical reviews",
        )
    }

    fn assert_unchanged(&self) -> Result<(), String> {
        let db = self.rounds.db();
        let db = lock_db(&db);
        let before = self.before();
        ensure(
            db.workflows == before.workflows
                && db.reviews == before.reviews
                && db.tasks == before.tasks
                && db.attempts == before.attempts
                && db.receipts == before.receipts
                && db.budgets == before.budgets
                && db.actions == before.actions
                && db.control_receipts == before.control_receipts
                && db.events == before.events
                && db.job_notifications == before.job_notifications,
            "refused recovery must leave all rows and notifications unchanged",
        )
    }
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "Forge can inspect a stopped linked-base preparation",
            |world: &mut World, _| {
                world.seed(Failure::LinkedBase);
                Ok(())
            },
        )
        .given(
            "Forge can inspect workspace contention with a later source readiness receipt",
            |world, _| {
                world.seed(Failure::WorkspaceBusy);
                Ok(())
            },
        )
        .given(
            "Forge can inspect historical contention with a later source readiness receipt",
            |world, _| {
                world.seed(Failure::HistoricalBusy);
                Ok(())
            },
        )
        .when(
            "a coordinator repeats the preparation retry request",
            repeated,
        )
        .when(
            "a coordinator repeats the source readiness request",
            repeated,
        )
        .when("recovery encounters {}", |world, args| {
            world.alter_and_recover(&args[0])
        })
        .then(
            "one pending successor uses the next revision and infrastructure retry",
            |world, _| world.assert_successor(true),
        )
        .then(
            "one pending successor uses the same revision and counters",
            |world, _| world.assert_successor(false),
        )
        .then(
            "the failed review and stopped attempt remain historical",
            |world, _| world.assert_historical(),
        )
        .then("the operation is rejected with {} and {}", |world, args| {
            let status = args[0].parse::<u16>().unwrap();
            assert_eq!(
                world.result.as_ref().unwrap().as_ref().unwrap_err(),
                &WorkError::rejected(status, args[1].clone()),
            );
            Ok(())
        })
        .then(
            "the recovery leaves all rows and notifications unchanged",
            |world, _| world.assert_unchanged(),
        )
}

fn repeated(world: &mut World, _: &[String]) -> Result<(), String> {
    world.snapshot();
    world.result = Some(world.recover());
    world.replay = Some(world.recover());
    Ok(())
}

#[test]
fn preparation_ingress_feature() {
    let report = verify(
        include_str!("../../features/saga_preparation_ingress.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_preparation_ingress.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 11);
}
