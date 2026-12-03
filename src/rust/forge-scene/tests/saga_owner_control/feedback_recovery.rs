use super::*;
use forge_work::context_recovery::{
    FeedbackRecoveryProvider, PeerFeedbackRecoveryProvider, LEGACY_SUMMARY, PEER_FAILURE_SUMMARY,
    RECOVERY_SUMMARY,
};
use forge_work::recovery_contract::RECOVERY_PREFIX;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::workflow::RunOnceHook;
use saga_harness::record_event;

const STOPPED_ATTEMPT: Uuid = Uuid::from_u128(962);
const PACKET: Uuid = Uuid::from_u128(963);
const OUTCOME: &str = "9292929292929292929292929292929292929292929292929292929292929292";
const REPAIR_ACTION: &str = "feedback-delivery-retry:00000000-0000-0000-0000-0000000003c2";

fn feedback_rows() -> SharedDb {
    let db = seed();
    let mut state = lock_db(&db);
    let task = blocked_task_id().to_string();
    let workflow = native_workflow_id().to_string();
    let workflow_row = state.workflows.get_mut(&workflow).unwrap();
    workflow_row["escalation_reason"] = json!("Agent stopped: needs_reconcile");
    let review = state.reviews.get_mut(&REVIEW.to_string()).unwrap();
    review["status"] = json!("repair");
    review["feedback_id"] = json!(PACKET.to_string());
    review["verification"]["checks_passed"] = json!(false);
    review["verification"]["delivery_failure"] =
        json!({"build": {"reason": "feedback unavailable"}});
    let feedback = json!({
        "version": 1, "feedback_id": PACKET.to_string(), "task_id": task,
        "parent_attempt_id": AUTHOR_ATTEMPT.to_string(), "plan_decision_id": PLAN.to_string(),
        "source_revision": 7, "parent_result_sha256": review["parent_result_sha256"],
        "reconciliation_receipt_id": INITIAL_RECEIPT.to_string(), "workspace_digest": WORKSPACE,
        "workspace_digest_kind": "native_receipt", "candidate_commit": review["candidate_commit"],
        "integration_base": review["base_revision"], "gate_manifest_sha256": review["gate_manifest_sha256"],
        "round": 2, "disposition": "repair", "agent_profile": "agy-author",
        "summary": "The build feedback needs another delivery.", "findings": [],
    }).to_string();
    let feedback_hash = sha256_hex(feedback.as_bytes());
    let author = state.tasks.get_mut(&task).unwrap();
    author["status"] = json!("needs_reconcile");
    author["revision"] = json!(8);
    author["latest_attempt_id"] = json!(STOPPED_ATTEMPT.to_string());
    author["feedback_id"] = json!(PACKET.to_string());
    author["feedback_sha256"] = json!(feedback_hash);
    let attempt = json!({
        "attempt_id": STOPPED_ATTEMPT.to_string(), "task_id": task, "workflow_id": workflow,
        "owner_id": "owner", "project_alias": PROJECT, "attempt_no": 2,
        "phase": "stopped", "outcome": "needs_reconcile", "summary": RECOVERY_SUMMARY,
        "reservation_active": false, "unit_name": STOP_UNIT,
        "finished_at": REVIEWED_AT, "published_at": REVIEWED_AT,
        "feedback_id": PACKET.to_string(), "feedback_sha256": feedback_hash,
        "resume_workspace_digest": WORKSPACE, "pinned_recipe": author["pinned_recipe"],
        "recipe_digest": author["recipe_digest"], "plan_decision_id": PLAN.to_string(),
        "outcome_digest": OUTCOME,
        "publish_receipt": {"result": null, "status": "needs_reconcile", "outcome": "needs_reconcile",
            "task_id": task, "revision": 8, "attempt_id": STOPPED_ATTEMPT.to_string(),
            "project_alias": PROJECT, "outcome_digest": OUTCOME},
    });
    state.attempts.insert(STOPPED_ATTEMPT.to_string(), attempt);
    let receipt = state.receipts.get_mut(&STOP_RECEIPT.to_string()).unwrap();
    receipt["attempt_id"] = json!(STOPPED_ATTEMPT.to_string());
    receipt["task_revision"] = json!(8);
    receipt["project_alias"] = json!(PROJECT);
    receipt["owner_id"] = json!("owner");
    state.feedback.insert(PACKET.to_string(), json!({
        "feedback_id": PACKET.to_string(), "parent_attempt_id": AUTHOR_ATTEMPT.to_string(),
        "task_id": task, "review_id": REVIEW.to_string(), "project_alias": PROJECT, "owner_id": "owner",
        "feedback_json": feedback, "feedback_sha256": feedback_hash,
    }));
    record_event(
        &mut state,
        PROJECT,
        blocked_task_id(),
        "needs_reconcile",
        json!({"attempt_id": STOPPED_ATTEMPT.to_string()}),
        &Actor::new(ActorKind::System, "worker-fixture"),
        None,
        None,
        false,
    );
    drop(state);
    db
}

fn store(db: SharedDb, retry_events: bool) -> Rc<WorkflowStore> {
    let world = World {
        db: Some(db),
        ..World::default()
    };
    Rc::new(world.native_store_with_retry_events(repair_policy(), retry_events))
}

fn snapshot(db: &SharedDb) -> Value {
    let state = lock_db(db);
    json!({"workflow": persisted(&state), "retry_events": state.retry_events})
}

#[derive(Default)]
struct Recovery {
    db: Option<SharedDb>,
    before: Value,
    result: Option<Result<Value, WorkError>>,
    first_receipt: Option<Value>,
}

impl Recovery {
    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }

    fn capture(&mut self) {
        self.before = snapshot(self.db());
    }

    fn request(&mut self, revision: i64, key: &str) {
        let provider = FeedbackRecoveryProvider::new(store(self.db().clone(), true));
        self.result = Some(provider.retry(PROJECT, blocked_task_id(), revision, STOP_RECEIPT, key));
    }

    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(receipt)) => Ok(receipt),
            other => Err(format!(
                "expected a feedback recovery receipt, got {other:?}"
            )),
        }
    }
}

fn queued(world: &Recovery) -> Result<(), String> {
    let state = lock_db(world.db());
    let task = &state.tasks[&blocked_task_id().to_string()];
    let workflow = &state.workflows[&native_workflow_id().to_string()];
    let action = state
        .actions
        .values()
        .find(|row| row["source_key"] == REPAIR_ACTION)
        .ok_or_else(|| "no feedback recovery action for the stopped attempt".to_string())?;
    let receipt = &action["finish_receipt"]["receipt"];
    let events = state.task_events(blocked_task_id());
    let (Some(witness), [resumed, checkpoint]) = (
        events.iter().find(|row| row["kind"] == "needs_reconcile"),
        &events[events.len().saturating_sub(2)..],
    ) else {
        return Err("expected one stop witness, resume event and recovery checkpoint".into());
    };
    let historical = world.before["workflow"]["events"].as_array().unwrap();
    ensure(
        state.events.len() == historical.len() + 2
            && state.events[..historical.len()] == *historical,
        "recovery must retain the original events",
    )?;
    let note = resumed["payload"]["note"].as_str().unwrap_or_default();
    let proof = note
        .strip_prefix(RECOVERY_PREFIX)
        .and_then(|body| serde_json::from_str::<Value>(body).ok())
        .ok_or_else(|| "missing source-bound recovery note".to_string())?;
    ensure(
        task["status"] == "queued" && task["revision"] == 9
            && task["latest_attempt_id"] == STOPPED_ATTEMPT.to_string()
            && task["feedback_id"] == PACKET.to_string()
            && task["resume_workspace_digest"] == WORKSPACE
            && workflow["enabled"] == true && workflow["phase"] == "repair"
            && action["status"] == "completed"
            && action["intent"]["source_attempt_id"] == STOPPED_ATTEMPT.to_string()
            && action["intent"]["source_event_id"] == witness["event_id"]
            && action["intent"]["retry_event"]["status"] == "reserved"
            && action["finish_receipt"]["status"] == "feedback_delivery_recovered"
            && receipt["task_id"] == blocked_task_id().to_string() && receipt["revision"] == 9
            && receipt["base_revision"] == 8 && receipt["status"] == "queued"
            && resumed["kind"] == "resumed"
            && resumed["actor_id"] == "context-recovery" && checkpoint["actor_id"] == "context-recovery"
            && checkpoint["payload"]["stage"] == "feedback_delivery_recovered"
            && checkpoint["payload"]["receipt"] == *receipt
            && proof["feedback_id"] == PACKET.to_string() && proof["feedback_parent_attempt_id"] == AUTHOR_ATTEMPT.to_string()
            && proof["stopped_attempt_id"] == STOPPED_ATTEMPT.to_string()
            && proof["workspace_digest"] == WORKSPACE && proof["reconciliation_receipt_id"] == STOP_RECEIPT.to_string()
            && state.job_notifications == 1
            && json!(state.reviews) == world.before["workflow"]["reviews"]
            && json!(state.attempts) == world.before["workflow"]["attempts"]
            && json!(state.feedback) == world.before["workflow"]["feedback"]
            && json!(state.budgets) == world.before["workflow"]["budgets"],
        "resume must preserve the original feedback, attempts and local review while queuing the approved task once",
    )
}

#[test]
fn native_feedback_recovery_contract() {
    let steps = Steps::<Recovery>::new()
        .given("the workflow can recover an approved repair with temporarily unavailable build feedback", |world, _| {
            world.db = Some(feedback_rows());
            world.capture();
            Ok(())
        })
        .when("the stopped task is submitted for recovery", |world, _| {
            world.request(8, "feedback-owner-1");
            Ok(())
        })
        .when("the recovery scan runs twice for a legacy failure summary", |world, _| {
            lock_db(world.db()).attempts.get_mut(&STOPPED_ATTEMPT.to_string()).unwrap()["summary"] = json!(LEGACY_SUMMARY);
            world.capture();
            let provider = FeedbackRecoveryProvider::new(store(world.db().clone(), true));
            provider.run_once().map_err(|error| error.to_string())?;
            let after = snapshot(world.db());
            provider.run_once().map_err(|error| error.to_string())?;
            ensure(snapshot(world.db()) == after, "the second scan must leave the queued task alone")
        })
        .when("the stopped task requests recovery with {}", |world, args| {
            {
                let mut state = lock_db(world.db());
                match args[0].as_str() {
                    "a stale task revision" | "an invalid key" => {}
                    "a changed workflow reason" => state.workflows.get_mut(&native_workflow_id().to_string())
                        .unwrap()["escalation_reason"] = json!("An operator closed this investigation."),
                    "a published result on the stopped attempt" => state.attempts.get_mut(&STOPPED_ATTEMPT.to_string())
                        .unwrap()["result_sha256"] = json!(OUTCOME),
                    "a different stop proof" => state.receipts.get_mut(&STOP_RECEIPT.to_string())
                        .unwrap()["stop_proof"]["unit_name"] = json!("unrelated.scope"),
                    "no matching stop witness" => state.events.last_mut().unwrap()["payload"]["attempt_id"] = json!(AUTHOR_ATTEMPT.to_string()),
                    "damaged feedback bytes" => state.feedback.get_mut(&PACKET.to_string())
                        .unwrap()["feedback_json"] = json!("{}"),
                    "a changed source review" => state.reviews.get_mut(&REVIEW.to_string())
                        .unwrap()["parent_result_sha256"] = json!(OUTCOME),
                    "unconfirmed source cleanup" => state.reviews.get_mut(&REVIEW.to_string())
                        .unwrap()["verification"]["cleanup_confirmed"] = json!(false),
                    "a failed sibling" => state.tasks.get_mut(&CRITIC_TASK.to_string()).unwrap()["status"] = json!("failed"),
                    "no ready reviewer" => {
                        state.readiness[0]["profiles"].as_array_mut().unwrap().pop();
                    }
                    "recent recovery history" => {
                        let previous = Uuid::from_u128(964).to_string();
                        let prior = state.now_iso();
                        state.actions.insert(previous.clone(), json!({
                            "action_id": previous, "workflow_id": native_workflow_id().to_string(),
                            "kind": "decide", "source_key": "feedback-delivery-retry:previous",
                            "status": "completed", "created_at": prior,
                        }));
                    }
                    other => return Err(format!("unknown recovery condition: {other}")),
                }
            }
            world.capture();
            let revision = if args[0] == "a stale task revision" { 7 } else { 8 };
            let key = if args[0] == "an invalid key" { "invalid key" } else { "feedback-owner-1" };
            world.request(revision, key);
            Ok(())
        })
        .when("the previous recovery is replayed with {}", |world, args| {
            world.request(8, "feedback-owner-1");
            world.first_receipt = Some(world.receipt()?.clone());
            let key = match args[0].as_str() {
                "the same request" => "feedback-owner-1",
                "a different key" => "feedback-owner-2",
                "missing finish evidence" => {
                    let mut state = lock_db(world.db());
                    let action = state.actions.values_mut().find(|row| row["source_key"] == REPAIR_ACTION).unwrap();
                    action["finish_receipt"] = Value::Null;
                    "feedback-owner-1"
                }
                other => return Err(format!("unknown replay condition: {other}")),
            };
            world.capture();
            world.request(8, key);
            Ok(())
        })
        .when("peer feedback recovery is attempted with {}", |world, args| {
            let enabled = match args[0].as_str() {
                "no retry event provider" => false,
                "only build feedback evidence" => {
                    let mut state = lock_db(world.db());
                    state.attempts.get_mut(&STOPPED_ATTEMPT.to_string()).unwrap()["summary"] = json!(PEER_FAILURE_SUMMARY);
                    true
                }
                other => return Err(format!("unknown peer recovery condition: {other}")),
            };
            world.capture();
            let provider = PeerFeedbackRecoveryProvider::new(store(world.db().clone(), enabled));
            world.result = Some(provider.retry(PROJECT, blocked_task_id(), 8, STOP_RECEIPT, "feedback-peer-1"));
            Ok(())
        })
        .then("the existing repair requeues with the source-bound feedback recovery note", |world, _| queued(world))
        .then("the original recovery receipt is returned without new effects", |world, _| {
            ensure(Some(world.receipt()?) == world.first_receipt.as_ref() && snapshot(world.db()) == world.before,
                "identical replay must reuse the existing receipt and preserve the recorded effects")
        })
        .then("the recovery is rejected with status {} and code {} without effects", |world, args| {
            let status = args[0].parse().map_err(|_| "invalid status".to_string())?;
            ensure(world.result.as_ref() == Some(&Err(WorkError::rejected(status, &args[1]))),
                &format!("expected {status} {}, got {:?}", args[1], world.result))?;
            ensure(snapshot(world.db()) == world.before,
                "recovery refusal must leave the workflow state and consumed allowance unchanged")
        });
    let report = verify(
        include_str!("../../features/saga_feedback_recovery.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 19);
}

#[path = "peer_feedback_recovery.rs"]
mod peer_feedback_recovery;
