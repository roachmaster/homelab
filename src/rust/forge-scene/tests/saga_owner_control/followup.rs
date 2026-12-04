use super::*;
use forge_work::owner_control::{followup_source_key, MAX_OWNER_SOURCE_ACTIONS};

const FEATURE: &str = include_str!("../../features/saga_owner_followup.feature");

fn stage_fresh_followup(db: &SharedDb, index: usize) -> ReviewerCorrectionResume {
    let id = |offset| Uuid::from_u128(1_000_000 + index as u128 * 20 + offset);
    let attempt = id(1);
    let review = id(2);
    let peer = id(3);
    let critic_task = id(4);
    let critic_attempt = id(5);
    let stop = id(6);
    let prior_stop = id(7);
    let action = id(8);
    let author = blocked_task_id().to_string();
    let mut state = lock_db(db);
    let reviewed_at = state.now_iso();
    let stopped_at = state.now_iso();
    let task = state.tasks.get_mut(&author).unwrap();
    let revision = task["revision"].as_i64().unwrap() + 2;
    task["revision"] = json!(revision);
    task["status"] = json!("awaiting_review");
    task["latest_attempt_id"] = json!(attempt.to_string());
    let workflow = state
        .workflows
        .get_mut(&native_workflow_id().to_string())
        .unwrap();
    workflow["enabled"] = json!(false);
    workflow["phase"] = json!("escalated");
    workflow["escalation_reason"] = json!("owner_continuation_exhausted");

    let source = format!("Retained implementation for reviewed follow-up {index}.");
    let digest = sha256_hex(source.as_bytes());
    let mut source_attempt = state.attempts[&AUTHOR_ATTEMPT.to_string()].clone();
    source_attempt["attempt_id"] = json!(attempt.to_string());
    source_attempt["result_sha256"] = json!(digest);
    source_attempt["content"] = json!(source);
    source_attempt["published_at"] = json!(reviewed_at);
    state.attempts.insert(attempt.to_string(), source_attempt);

    let mut source_review = state.reviews[&REVIEW.to_string()].clone();
    source_review["review_id"] = json!(review.to_string());
    source_review["review_no"] = json!(2 + index);
    source_review["source_revision"] = json!(revision);
    source_review["status"] = json!("awaiting_review");
    source_review["attempt_id"] = json!(attempt.to_string());
    source_review["reconciliation_receipt_id"] = json!(prior_stop.to_string());
    source_review["parent_result_sha256"] = json!(digest);
    source_review["finish_token"] = json!("fresh-source-verification");
    source_review["finish_receipt"] = json!({
        "review_id": review.to_string(), "status": "awaiting_review", "outcome": {
            "disposition": "awaiting_review", "candidate_commit": source_review["candidate_commit"],
            "gate_manifest_sha256": source_review["gate_manifest_sha256"], "verification": source_review["verification"],
        }
    });
    state.reviews.insert(review.to_string(), source_review);

    let mut peer_review = state.workflow_reviews[&PEER.to_string()].clone();
    let mut target: Value =
        serde_json::from_str(peer_review["target_json"].as_str().unwrap()).unwrap();
    for (key, value) in [
        ("workflow_review_id", json!(peer.to_string())),
        ("reviewer_task_id", json!(critic_task.to_string())),
        ("review_id", json!(review.to_string())),
        ("source_attempt_id", json!(attempt.to_string())),
        ("source_result_sha256", json!(digest)),
        ("source_revision", json!(revision)),
        ("source_text", json!(source)),
    ] {
        target[key] = value;
    }
    let target_json = target.to_string();
    let target_sha256 = sha256_hex(target_json.as_bytes());
    let mut verdict: Value =
        serde_json::from_str(peer_review["verdict_json"].as_str().unwrap()).unwrap();
    for key in [
        "workflow_review_id",
        "source_attempt_id",
        "source_result_sha256",
        "source_revision",
    ] {
        verdict[key] = target[key].clone();
    }
    verdict["context_sha256"] = json!(target_sha256);
    let verdict_json = verdict.to_string();
    let verdict_sha256 = sha256_hex(verdict_json.as_bytes());
    for (key, value) in [
        ("workflow_review_id", json!(peer.to_string())),
        ("reviewer_task_id", json!(critic_task.to_string())),
        ("source_review_id", json!(review.to_string())),
        ("source_attempt_id", json!(attempt.to_string())),
        ("source_result_sha256", json!(digest)),
        ("source_revision", json!(revision)),
        ("created_at", json!(reviewed_at)),
        ("updated_at", json!(reviewed_at)),
        ("target_json", json!(target_json)),
        ("target_sha256", json!(target_sha256)),
        ("verdict_json", json!(verdict_json)),
        ("verdict_sha256", json!(verdict_sha256)),
        ("reviewer_attempt_id", json!(critic_attempt.to_string())),
        ("reviewer_result_sha256", json!(verdict_sha256)),
    ] {
        peer_review[key] = value;
    }
    state.workflow_reviews.insert(peer.to_string(), peer_review);

    let mut critic = state.tasks[&CRITIC_TASK.to_string()].clone();
    critic["id"] = json!(critic_task.to_string());
    critic["latest_attempt_id"] = json!(critic_attempt.to_string());
    critic["workflow_review_id"] = json!(peer.to_string());
    state.tasks.insert(critic_task.to_string(), critic);
    let mut critic_attempt_row = state.attempts[&CRITIC_ATTEMPT.to_string()].clone();
    critic_attempt_row["attempt_id"] = json!(critic_attempt.to_string());
    critic_attempt_row["task_id"] = json!(critic_task.to_string());
    critic_attempt_row["workflow_review_id"] = json!(peer.to_string());
    critic_attempt_row["review_target_sha256"] = json!(target_sha256);
    critic_attempt_row["content"] = json!(verdict_json);
    critic_attempt_row["result_sha256"] = json!(verdict_sha256);
    state
        .attempts
        .insert(critic_attempt.to_string(), critic_attempt_row);

    let mut handoff = state.actions[&PEER_ACTION.to_string()].clone();
    handoff["action_id"] = json!(action.to_string());
    handoff["workflow_review_id"] = json!(peer.to_string());
    handoff["finish_receipt"]["workflow_review_id"] = json!(peer.to_string());
    handoff["finish_receipt"]["review_id"] = json!(review.to_string());
    handoff["finish_receipt"]["reason"] = json!("owner_continuation_exhausted");
    state.actions.insert(action.to_string(), handoff);
    let mut receipt = state.receipts[&STOP_RECEIPT.to_string()].clone();
    receipt["receipt_id"] = json!(stop.to_string());
    receipt["task_revision"] = json!(revision);
    receipt["created_at"] = json!(stopped_at);
    receipt["attempt_id"] = json!(attempt.to_string());
    receipt["stop_proof"]["checked_at"] = json!(stopped_at);
    state.receipts.insert(stop.to_string(), receipt);
    ReviewerCorrectionResume {
        expected_revision: revision,
        reconciliation_receipt_id: stop,
        idempotency_key: format!("owner-followup-{index}"),
        ..command()
    }
}

#[derive(Default)]
struct Followup {
    db: Option<SharedDb>,
    baseline: Value,
    current: Option<ReviewerCorrectionResume>,
    result: Option<Result<Option<Value>, WorkError>>,
    accepted_receipt: Option<Value>,
}

impl Followup {
    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }
    fn snapshot(&mut self) {
        let snapshot = persisted(&lock_db(self.db()));
        self.baseline = snapshot;
    }
    fn authorize(&mut self) {
        self.result = Some(provider(self.db().clone()).resume(self.current.as_ref().unwrap()));
    }
    fn receipt(&self) -> Result<&Value, String> {
        match &self.result {
            Some(Ok(Some(receipt))) => Ok(receipt),
            result => Err(format!("expected continuation receipt, got {result:?}")),
        }
    }
}

#[test]
fn native_owner_followup_contract() {
    let steps = Steps::<Followup>::new()
        .given("an escalated workflow can retain a new stopped source after an owner continuation", |world, _| {
            let db = seed();
            let accepted = provider(db.clone()).resume(&command()).map_err(|err| err.to_string())?;
            ensure(accepted.is_some(), "initial continuation did not run")?;
            world.current = Some(stage_fresh_followup(&db, 1));
            world.db = Some(db);
            world.snapshot();
            Ok(())
        })
        .when("the owner continues the new reviewed source", |world, _| {
            world.authorize();
            Ok(())
        })
        .then("the new manual action links the original authorization without replenishing either allowance", |world, _| {
            let receipt = world.receipt()?;
            let state = lock_db(world.db());
            let prior = state.actions.values().find(|row| row["source_key"] == owner_source_key(native_workflow_id()))
                .ok_or("missing original owner action")?;
            let action = state.actions.values().find(|row| row["intent"]["policy"] == OWNER_CODE_FOLLOWUP)
                .ok_or("missing follow-up owner action")?;
            let peer = Uuid::parse_str(action["intent"]["peer_review_id"].as_str().ok_or("missing peer ID")?)
                .map_err(|error| error.to_string())?;
            let task = &state.tasks[&blocked_task_id().to_string()];
            ensure(receipt["base_revision"] == 10 && receipt["revision"] == 11
                && task["status"] == "queued" && task["auto_repair"] == false
                && action["source_key"] == followup_source_key(native_workflow_id(), peer)
                && action["intent"]["previous_owner_action_id"] == prior["action_id"]
                && action["intent"]["previous_peer_review_id"] == prior["intent"]["peer_review_id"]
                && action["intent"]["manual_source_sequence"] == 2
                && action["intent"]["automatic_allowance_renewed"] == false
                && state.job_notifications == 2 && state.feedback.len() == 2
                && json!(state.budgets) == world.baseline["budgets"],
                "expected one new action linked to its immediately preceding source and unchanged repair budget")
        })
        .when("the same follow-up request is sent twice", |world, _| {
            world.authorize();
            world.accepted_receipt = Some(world.receipt()?.clone());
            world.snapshot();
            world.authorize();
            Ok(())
        })
        .then("the saved follow-up receipt is returned without creating another action", |world, _| {
            ensure(world.accepted_receipt.as_ref() == Some(world.receipt()?)
                && persisted(&lock_db(world.db())) == world.baseline,
                "the replay must return the saved receipt and leave durable state alone")
        })
        .when("the completed follow-up has lost its matching control receipt", |world, _| {
            world.authorize();
            world.receipt()?;
            {
                let mut state = lock_db(world.db());
                state.control_receipts.retain(|_, row| row["idempotency_key"] != "owner-followup-1");
            }
            world.snapshot();
            world.authorize();
            Ok(())
        })
        .when("a historical review has lost its source hash", |world, _| {
            lock_db(world.db()).reviews.get_mut(&REVIEW.to_string()).unwrap()["parent_result_sha256"] = Value::Null;
            world.snapshot();
            world.authorize();
            Ok(())
        })
        .when("the fresh review finish receipt no longer matches verification", |world, _| {
            lock_db(world.db()).reviews.get_mut(&Uuid::from_u128(1_000_022).to_string()).unwrap()
                ["finish_receipt"]["outcome"]["verification"] = Value::Null;
            world.snapshot();
            world.authorize();
            Ok(())
        })
        .when("all 32 manual source turns are consumed before the next request", |world, _| {
            let db = world.db().clone();
            let owner = provider(db.clone());
            for index in 1..MAX_OWNER_SOURCE_ACTIONS {
                let request = if index == 1 {
                    world.current.as_ref().unwrap().clone()
                } else {
                    stage_fresh_followup(&db, index)
                };
                let receipt = owner.resume(&request).map_err(|err| format!("source turn {index}: {err}"))?;
                ensure(receipt.is_some(), format!("source turn {index} did not execute"))?;
            }
            world.current = Some(stage_fresh_followup(&db, MAX_OWNER_SOURCE_ACTIONS));
            world.snapshot();
            world.authorize();
            Ok(())
        })
        .then("the follow-up is rejected with code {} and no committed effects", |world, args| {
            let expected = Err(WorkError::rejected(409, args[0].as_str()));
            ensure(world.result.as_ref() == Some(&expected), format!("expected {expected:?}, got {:?}", world.result))?;
            ensure(persisted(&lock_db(world.db())) == world.baseline, "the rejection must leave durable state untouched")
        });
    let report = verify(FEATURE, &steps).unwrap();
    assert_eq!(report.scenarios, 6);
}
