use super::*;
use forge_work::owner_reverification::{source_key, POLICY, V1};

const FEATURE: &str = include_str!("../../features/saga_owner_reverification.feature");

fn seed_reverification() -> Result<(SharedDb, ReviewDecideRequest), String> {
    let db = seed_verification()?;
    let v1 = provider(db.clone())
        .review_decide(&retry_command())
        .map_err(|error| error.to_string())?
        .ok_or("missing first verification retry")?;
    ensure(
        v1.get("actor").is_none(),
        "the Rust decision transition returns only the control receipt fields",
    )?;
    let review_id = v1["review_id"]
        .as_str()
        .ok_or("missing first retry review ID")?
        .to_string();
    let mut state = lock_db(&db);
    let workflow = state
        .workflows
        .get_mut(&native_workflow_id().to_string())
        .unwrap();
    workflow["enabled"] = json!(false);
    workflow["phase"] = json!("escalated");
    workflow["escalation_reason"] = json!("no_progress");
    state.workflow_tx_owner = Some("owner".into());
    state.attempts.get_mut(&RETRY_ATTEMPT.to_string()).unwrap()["outcome"] =
        json!("awaiting_review");
    let previous = state.reviews[&FAILED_REVIEW.to_string()].clone();
    let candidate = "9".repeat(40);
    let gate = "a".repeat(64);
    let mut verification = previous["verification"].clone();
    verification["delivery_failure"]["tested_candidate"] = json!(candidate);
    verification["delivery_failure"]["build"]["build_number"] = json!(29);
    for check in verification["checks"].as_array_mut().unwrap() {
        check["head_sha"] = json!(candidate);
        check["status"] = if check["check_id"] == "make-ci" {
            json!("failed")
        } else {
            json!("not_run")
        };
    }
    let witness = json!({
        "finding_id": "candidate-ci", "category": "infrastructure", "summary": "Candidate verification failed.",
        "diagnostic_code": "verification_failed", "check_id": "make-ci",
        "evidence_digest": sha256_canonical(&verification["checks"]),
    });
    let source = state
        .reviews
        .get_mut(&review_id)
        .ok_or("first retry review missing")?;
    source["status"] = json!("handoff");
    source["reason"] = json!("no_progress");
    source["finish_token"] = json!("verification-finished");
    source["candidate_commit"] = json!(candidate);
    source["gate_manifest_sha256"] = json!(gate);
    source["verification"] = verification.clone();
    source["finish_receipt"] = json!({
        "status":"handoff", "review_id":review_id,
        "outcome":{"disposition":"handoff","reason":"no_progress","candidate_commit":candidate,
            "gate_manifest_sha256":gate,"verification":verification,"findings":[witness]},
    });
    drop(state);
    let request = ReviewDecideRequest {
        review_id: Uuid::parse_str(&review_id).map_err(|error| error.to_string())?,
        expected_revision: 11,
        idempotency_key: "owner-reverify-001".into(),
        ..retry_command()
    };
    Ok((db, request))
}

#[test]
fn native_owner_reverification_contract() {
    let steps = Steps::<Verification>::new()
        .given("the owner can retain a failed CI result after the first verification retry", |world, _| {
            let (db, request) = seed_reverification()?;
            world.db = Some(db);
            world.request = Some(request);
            let state = persisted(&lock_db(world.db()));
            world.baseline = state;
            Ok(())
        })
        .given("historical verification receipts may carry the authenticated operator actor", |world, _| {
            let snapshot = {
                let mut state = lock_db(world.db());
                let actor = json!({"kind":"operator","id":"owner"});
                state.actions.values_mut().find(|row| row["intent"]["policy"] == V1).unwrap()
                    ["finish_receipt"]["receipt"]["actor"] = actor.clone();
                state.control_receipts.values_mut().find(|row| row["action"] == "review_decide").unwrap()
                    ["receipt_json"]["actor"] = actor;
                persisted(&state)
            };
            world.baseline = snapshot;
            Ok(())
        })
        .when("the owner asks to verify the same stopped artifact again", |world, _| {
            world.retry();
            Ok(())
        })
        .then("the linked review advances the manual count beyond the automatic allowance and preserves the failed evidence", |world, _| {
            let state = lock_db(world.db());
            let receipt = world.receipt()?;
            let new_id = receipt["review_id"].as_str().ok_or("missing new review")?;
            let reviewed = world.request.as_ref().unwrap().review_id;
            let action = state.actions.values().find(|row| row["source_key"] == source_key(native_workflow_id(), reviewed))
                .ok_or("missing reverification action")?;
            let prior_reviews = world.baseline["reviews"].as_object().unwrap();
            let created = &state.reviews[new_id];
            let chain = action["intent"]["source_lineage"].as_array().ok_or("missing source chain")?;
            ensure(receipt["revision"] == 12 && created["status"] == "pending" && created["verification"] == json!({})
                && created["previous_review_id"] == reviewed.to_string() && created["attempt_id"] == RETRY_ATTEMPT.to_string()
                && created["infrastructure_retries"] == 2 && action["intent"]["automatic_max_infrastructure_retries"] == 1
                && action["intent"]["automatic_allowance_renewed"] == false && action["intent"]["policy"] == POLICY
                && action["intent"]["published_revision"] == 10
                && prior_reviews.iter().all(|(id, row)| state.reviews.get(id) == Some(row))
                && chain.len() == 1 && chain[0]["policy"] == V1
                && chain[0]["previous_review_id"] == FAILED_REVIEW.to_string() && chain[0]["review_id"] == reviewed.to_string()
                && json!(state.budgets) == world.baseline["budgets"] && state.job_notifications == 3,
                "expected one successor preserving the full failed lineage and automatic allowance")
        })
        .when("the owner repeats the completed manual verification request", |world, _| {
            world.retry();
            world.first_receipt = Some(world.receipt()?.clone());
            let snapshot = persisted(&lock_db(world.db()));
            world.baseline = snapshot;
            world.retry();
            Ok(())
        })
        .then("the receipt replays without another review or notification", |world, _| {
            ensure(world.first_receipt.as_ref() == Some(world.receipt()?)
                && persisted(&lock_db(world.db())) == world.baseline,
                "the manual retry must be idempotent")
        })
        .when("both historical receipts incorrectly claim another operator", |world, _| {
            let snapshot = {
                let mut state = lock_db(world.db());
                let actor = json!({"kind":"operator","id":"different-owner"});
                state.actions.values_mut().find(|row| row["intent"]["policy"] == V1).unwrap()
                    ["finish_receipt"]["receipt"]["actor"] = actor.clone();
                state.control_receipts.values_mut().find(|row| row["action"] == "review_decide").unwrap()
                    ["receipt_json"]["actor"] = actor;
                persisted(&state)
            };
            world.baseline = snapshot;
            world.retry();
            Ok(())
        })
        .when("the historical action receipt and control receipt disagree", |world, _| {
            let snapshot = {
                let mut state = lock_db(world.db());
                state.control_receipts.values_mut().find(|row| row["action"] == "review_decide").unwrap()
                    ["receipt_json"]["base_revision"] = json!(9);
                persisted(&state)
            };
            world.baseline = snapshot;
            world.retry();
            Ok(())
        })
        .then("the source chain is rejected without creating any successor", |world, _| {
            ensure(world.result == Some(Err(WorkError::rejected(409, "result_mismatch")))
                && persisted(&lock_db(world.db())) == world.baseline,
                format!("the mismatched lineage must leave state alone, got {:?}", world.result))
        });
    let report = verify(FEATURE, &steps).unwrap();
    assert_eq!(report.scenarios, 5);
}
