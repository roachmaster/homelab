use super::*;
use forge_work::context_recovery::PEER_POLICY;

const PARENT: Uuid = Uuid::from_u128(966);
const PARENT_REVIEW: Uuid = Uuid::from_u128(967);

fn peer_feedback_rows() -> SharedDb {
    let db = feedback_rows();
    let mut state = lock_db(&db);
    let peer = &state.workflow_reviews[&PEER.to_string()];
    let verdict_digest = peer["verdict_sha256"].clone();
    let target_digest = peer["target_sha256"].clone();
    let child = state.tasks.get_mut(&blocked_task_id().to_string()).unwrap();
    child["parent_task_id"] = json!(PARENT.to_string());
    child["repair_source_review_id"] = json!(PARENT_REVIEW.to_string());
    child["workflow_feedback_review_id"] = json!(PEER.to_string());
    child["workflow_feedback_sha256"] = verdict_digest.clone();
    let attempt = state
        .attempts
        .get_mut(&STOPPED_ATTEMPT.to_string())
        .unwrap();
    attempt["repair_source_review_id"] = json!(PARENT_REVIEW.to_string());
    attempt["workflow_feedback_review_id"] = json!(PEER.to_string());
    attempt["workflow_feedback_sha256"] = verdict_digest;
    attempt["summary"] = json!(PEER_FAILURE_SUMMARY);
    state.tasks.get_mut(&CRITIC_TASK.to_string()).unwrap()["review_target_sha256"] = target_digest;
    state.reviews.get_mut(&REVIEW.to_string()).unwrap()["verification"]["checks_passed"] =
        json!(true);
    drop(state);
    db
}

fn peer_provider(world: &Recovery) -> PeerFeedbackRecoveryProvider {
    PeerFeedbackRecoveryProvider::new(store(world.db().clone(), true))
}

#[test]
fn native_peer_feedback_recovery_contract() {
    let steps = Steps::<Recovery>::new()
        .given("the child task can recover authenticated feedback from an independent revise verdict", |world, _| {
            world.db = Some(peer_feedback_rows());
            world.capture();
            Ok(())
        })
        .when("the peer recovery scan runs twice", |world, _| {
            let provider = peer_provider(world);
            provider.run_once().map_err(|error| error.to_string())?;
            let after = snapshot(world.db());
            provider.run_once().map_err(|error| error.to_string())?;
            ensure(snapshot(world.db()) == after, "the second scan must preserve the result")
        })
        .when("the child requests peer recovery with {}", |world, args| {
            {
                let mut state = lock_db(world.db());
                match args[0].as_str() {
                    "its distinct source and verdict digests" => {}
                    "a changed critic artifact" => state.attempts.get_mut(&CRITIC_ATTEMPT.to_string())
                        .unwrap()["content"] = json!("An unrelated reviewer artifact."),
                    "a changed stored source digest" => state.workflow_reviews.get_mut(&PEER.to_string())
                        .unwrap()["source_result_sha256"] = json!(OUTCOME),
                    "the original parent review reused as current" => {
                        state.tasks.get_mut(&blocked_task_id().to_string()).unwrap()["repair_source_review_id"] =
                            json!(REVIEW.to_string());
                        state.attempts.get_mut(&STOPPED_ATTEMPT.to_string()).unwrap()["repair_source_review_id"] =
                            json!(REVIEW.to_string());
                    }
                    "a different approved plan artifact" => state.attempts.get_mut(&PLAN_ATTEMPT.to_string())
                        .unwrap()["content"] = json!("Different work was approved."),
                    other => return Err(format!("unknown peer evidence variation: {other}")),
                }
            }
            world.capture();
            world.result = Some(peer_provider(world).retry(
                PROJECT, blocked_task_id(), 8, STOP_RECEIPT, "peer-source-bound-retry",
            ));
            Ok(())
        })
        .then("the child retains both identities and requeues only once", |world, _| {
            if world.result.is_some() {
                world.receipt()?;
            }
            let state = lock_db(world.db());
            let step = format!("peer-feedback-delivery-retry:{STOPPED_ATTEMPT}");
            let action = state.actions.values().find(|row| row["source_key"] == step)
                .ok_or_else(|| "missing child feedback recovery action".to_string())?;
            let peer = &state.workflow_reviews[&PEER.to_string()];
            let child = &state.tasks[&blocked_task_id().to_string()];
            let checkpoint = state.events.last().unwrap();
            ensure(
                peer["source_result_sha256"] != peer["verdict_sha256"]
                    && peer["source_result_sha256"] == state.attempts[&AUTHOR_ATTEMPT.to_string()]["result_sha256"]
                    && peer["verdict_sha256"] == state.attempts[&CRITIC_ATTEMPT.to_string()]["result_sha256"]
                    && child["status"] == "queued" && child["revision"] == 9
                    && child["parent_task_id"] == PARENT.to_string()
                    && child["workflow_feedback_sha256"] == peer["verdict_sha256"]
                    && action["intent"]["policy"] == PEER_POLICY
                    && action["intent"]["retry_event"]["status"] == "reserved"
                    && action["finish_receipt"]["status"] == "peer_feedback_delivery_recovered"
                    && action["finish_receipt"]["receipt"]["revision"] == 9
                    && checkpoint["payload"]["stage"] == "peer_feedback_delivery_recovered"
                    && checkpoint["payload"]["receipt"] == action["finish_receipt"]["receipt"]
                    && state.job_notifications == 1
                    && json!(state.workflow_reviews) == world.before["workflow"]["workflow_reviews"]
                    && json!(state.reviews) == world.before["workflow"]["reviews"]
                    && json!(state.attempts) == world.before["workflow"]["attempts"],
                "peer recovery must preserve both source identities and the independent review while resuming the child",
            )
        })
        .then("peer recovery reports a result mismatch without effects", |world, _| {
            ensure(
                world.result.as_ref() == Some(&Err(WorkError::rejected(409, "result_mismatch"))),
                &format!("expected result mismatch, got {:?}", world.result),
            )?;
            ensure(snapshot(world.db()) == world.before, "rejected peer recovery must have no effects")
        });
    let report = verify(
        include_str!("../../features/saga_peer_feedback_recovery.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 6);
}
