use super::*;
use forge_work::decision_requests::ReviewDecision;
use forge_work::owner_control::verification_source_key;
use forge_work::work_actors::{Actor, ActorKind};

const FEATURE: &str = include_str!("../../features/saga_owner_verification_retry.feature");
const RETRY_ATTEMPT: Uuid = Uuid::from_u128(720);
const FAILED_REVIEW: Uuid = Uuid::from_u128(721);
const RETRY_STOP: Uuid = Uuid::from_u128(722);
const HISTORICAL_SOURCE: Uuid = Uuid::from_u128(725);
const HISTORICAL_RETRY: Uuid = Uuid::from_u128(726);
const HISTORICAL_ACTION: Uuid = Uuid::from_u128(727);
const RETRY_STARTED: &str = "2026-11-27T03:00:00+00:00";
const RETRY_PUBLISHED: &str = "2026-11-27T03:01:00+00:00";
const RETRY_STOPPED: &str = "2026-11-27T03:02:00+00:00";

fn seed_verification() -> Result<SharedDb, String> {
    let db = seed();
    provider(db.clone())
        .resume(&command())
        .map_err(|err| err.to_string())?
        .ok_or("expected the original owner continuation")?;
    let mut state = lock_db(&db);
    let task_id = blocked_task_id().to_string();
    let workflow_id = native_workflow_id().to_string();
    let workflow = state.workflows.get_mut(&workflow_id).unwrap();
    workflow["enabled"] = json!(false);
    workflow["phase"] = json!("escalated");
    workflow["escalation_reason"] = json!("no_progress");
    let task = state.tasks.get_mut(&task_id).unwrap();
    task["latest_attempt_id"] = json!(RETRY_ATTEMPT.to_string());
    task["status"] = json!("awaiting_review");
    task["revision"] = json!(10);

    let result = "The owner-authorized implementation retained the approved scope.";
    let source_hash = sha256_hex(result.as_bytes());
    let candidate = "6".repeat(40);
    let main = "7".repeat(40);
    let gate = "8".repeat(64);
    let failure = json!({
        "version":1, "tested_candidate":candidate, "current_main":main, "conflict_paths":[],
        "build":{"provider":"jenkins","job":"forge-native-candidate","action_id":Uuid::from_u128(723).to_string(),
            "queue_id":19,"build_number":28}
    });
    let checks = ["make-ci", "browser-acceptance", "agent-runner-tests"].map(|id| {
        json!({
            "check_id":id.to_string(),"status":"not_run","head_sha":candidate
        })
    });
    let verification = json!({
        "delivery_failure":failure, "cleanup_confirmed":true, "checks_passed":false,
        "repair_requires_new_workspace":true, "integration_base":main,
        "checks":checks,
    });
    let witness = json!({
        "finding_id":"main-base","category":"infrastructure","summary":"The candidate lacks the current base.",
        "diagnostic_code":"main_ancestor_required","check_id":"main-integration",
        "evidence_digest":sha256_canonical(&failure),"actual":failure.to_string(),
    });
    let base_revision = task["base_revision"].clone();
    let recipe = task["pinned_recipe"].clone();
    let recipe_digest = task["recipe_digest"].clone();
    state.reviews.insert(
        FAILED_REVIEW.to_string(),
        json!({
            "review_id":FAILED_REVIEW.to_string(), "review_no":4, "task_id":task_id, "owner_id":"owner",
            "project_alias":PROJECT, "status":"handoff", "phase":"local", "reason":"no_progress",
            "source_revision":10, "attempt_id":RETRY_ATTEMPT.to_string(), "previous_review_id":REVIEW.to_string(),
            "base_revision":base_revision, "workspace_digest":WORKSPACE, "plan_decision_id":PLAN.to_string(),
            "candidate_commit":candidate, "gate_manifest_sha256":gate, "verification":verification,
            "parent_result_sha256":source_hash, "reconciliation_receipt_id":RETRY_STOP.to_string(),
            "round":2, "stagnant_rounds":0, "infrastructure_retries":0, "findings":[witness],
            "finish_token":"closed-delivery-verification", "owner_decision":"escalated",
            "finish_receipt":{"status":"handoff","review_id":FAILED_REVIEW.to_string(),"outcome":{
                "disposition":"handoff","reason":"no_progress","candidate_commit":candidate,
                "gate_manifest_sha256":gate,"verification":verification,"findings":[witness]
            }},
        }),
    );
    state.attempts.insert(RETRY_ATTEMPT.to_string(), json!({
        "attempt_id":RETRY_ATTEMPT.to_string(), "task_id":task_id, "phase":"stopped", "reservation_active":false,
        "started_at":RETRY_STARTED, "published_at":RETRY_PUBLISHED, "result_sha256":source_hash,
        "pinned_recipe":recipe, "recipe_digest":recipe_digest, "unit_name":STOP_UNIT, "content":result,
    }));
    state.receipts.insert(RETRY_STOP.to_string(), json!({
        "task_id":task_id, "receipt_id":RETRY_STOP.to_string(), "attempt_id":RETRY_ATTEMPT.to_string(),
        "task_revision":10, "workspace_digest":WORKSPACE, "created_at":RETRY_STOPPED,
        "stop_proof":{"checked_at":RETRY_STOPPED,"source":"systemd","scope_stopped":true,"unit_name":STOP_UNIT},
    }));
    for (id, number, retries, previous) in [
        (HISTORICAL_SOURCE, 1, 0, Value::Null),
        (HISTORICAL_RETRY, 3, 1, json!(HISTORICAL_SOURCE.to_string())),
    ] {
        state.reviews.insert(id.to_string(), json!({
            "review_id":id.to_string(),"review_no":number,"infrastructure_retries":retries,"previous_review_id":previous,
            "task_id":task_id,"project_alias":PROJECT,"owner_id":"owner","status":"handoff",
        }));
    }
    state.actions.insert(HISTORICAL_ACTION.to_string(), json!({
        "action_id":HISTORICAL_ACTION.to_string(),"workflow_id":workflow_id,"owner_id":"owner","project_alias":PROJECT,
        "kind":"decide","status":"completed","source_key":format!("native-deadline-retry:{workflow_id}"),
    }));
    drop(state);
    Ok(db)
}

fn retry_command() -> ReviewDecideRequest {
    ReviewDecideRequest {
        project_alias: PROJECT.into(),
        task_id: blocked_task_id(),
        expected_revision: 10,
        review_id: FAILED_REVIEW,
        decision: ReviewDecision::RetryInfrastructure,
        agent_profile: Some("agy-author".into()),
        note: "Recheck the stopped candidate against current main.".into(),
        idempotency_key: "owner-retry-001".into(),
        findings: json!([]),
        verified_finding_ids: vec![],
        recipe_digest: None,
        actor: Actor::new(ActorKind::Service, "fixture-request-bridge"),
    }
}

#[derive(Default)]
struct Verification {
    db: Option<SharedDb>,
    baseline: Value,
    result: Option<Result<Option<Value>, WorkError>>,
    first_receipt: Option<Value>,
    request: Option<ReviewDecideRequest>,
}

impl Verification {
    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }
    fn retry(&mut self) {
        self.result =
            Some(provider(self.db().clone()).review_decide(self.request.as_ref().unwrap()));
    }
    fn receipt(&self) -> Result<&Value, String> {
        match &self.result {
            Some(Ok(Some(receipt))) => Ok(receipt),
            result => Err(format!(
                "expected a verification retry receipt, got {result:?}"
            )),
        }
    }
}

#[test]
fn native_owner_verification_retry_contract() {
    let steps = Steps::<Verification>::new()
        .given("the owner can request verification after the continued source stops at a witnessed ancestry prerequisite", |world, _| {
            world.db = Some(seed_verification()?);
            world.request = Some(retry_command());
            let snapshot = persisted(&lock_db(world.db()));
            world.baseline = snapshot;
            Ok(())
        })
        .when("the owner requests another verification", |world, _| {
            world.retry();
            Ok(())
        })
        .then("one successor review is pending for the same stopped attempt at the next revision", |world, _| {
            let state = lock_db(world.db());
            let receipt = world.receipt()?;
            let id = receipt["review_id"].as_str().ok_or("missing successor review ID")?;
            let created = state.reviews.get(id).ok_or("successor review is missing")?;
            let task_id = blocked_task_id().to_string();
            let task = &state.tasks[&task_id];
            let workflow = &state.workflows[&native_workflow_id().to_string()];
            ensure(receipt["task_id"] == task_id && receipt["base_revision"] == 10 && receipt["revision"] == 11
                && state.reviews.len() == world.baseline["reviews"].as_object().unwrap().len() + 1
                && task["revision"] == 11 && task["status"] == "awaiting_review"
                && task["latest_attempt_id"] == RETRY_ATTEMPT.to_string() && task["auto_repair"] == false
                && workflow["enabled"] == true && workflow["phase"] == "checks"
                && created["status"] == "pending" && created["source_revision"] == 11
                && created["attempt_id"] == RETRY_ATTEMPT.to_string() && created["previous_review_id"] == FAILED_REVIEW.to_string()
                && created["workspace_digest"] == WORKSPACE && created["infrastructure_retries"] == 1
                && created["candidate_commit"].is_null() && created["gate_manifest_sha256"].is_null()
                && created["owner_decision"].is_null() && created["verification"] == json!({}),
                "expected one pending successor without copied verification")
        })
        .then("the prior failure evidence and spent allowances are preserved", |world, _| {
            let state = lock_db(world.db());
            let action = state.actions.values().find(|row| row["source_key"] == verification_source_key(native_workflow_id()))
                .ok_or("missing verification retry action")?;
            let control = state.control_receipts.values().find(|row| row["action"] == "review_decide")
                .ok_or("missing verification control receipt")?;
            let prior = world.baseline["reviews"].as_object().unwrap();
            ensure(prior.iter().all(|(id, record)| state.reviews.get(id) == Some(record))
                && json!(state.budgets) == world.baseline["budgets"]
                && action["intent"]["automatic_allowance_renewed"] == false
                && action["intent"]["repair_rounds"] == 2
                && action["intent"]["prior_recovery_history"] == json!({"native_deadline_recoveries":1,"verification_infrastructure_retries":1})
                && action["intent"]["delivery_failure"] == prior[&FAILED_REVIEW.to_string()]["verification"]["delivery_failure"]
                && action["finish_receipt"]["receipt"] == *world.receipt()?
                && control["receipt_json"] == *world.receipt()? && state.job_notifications == 2
                && state.events.last().unwrap()["actor_id"] == "owner",
                "expected the append and checkpoint to retain prior evidence, budgets and authenticated owner")
        })
        .when("the verification request is sent twice", |world, _| {
            world.retry();
            world.first_receipt = Some(world.receipt()?.clone());
            let snapshot = persisted(&lock_db(world.db()));
            world.baseline = snapshot;
            world.retry();
            Ok(())
        })
        .then("the original successor receipt is returned with no additional work", |world, _| {
            ensure(world.first_receipt.as_ref() == Some(world.receipt()?)
                && persisted(&lock_db(world.db())) == world.baseline,
                "replay must not append a second review or notification")
        })
        .when("the verification request changes under the completed key", |world, _| {
            world.retry();
            world.receipt()?;
            let snapshot = persisted(&lock_db(world.db()));
            world.baseline = snapshot;
            world.request.as_mut().unwrap().note = "Changed retry reason.".into();
            world.retry();
            Ok(())
        })
        .when("the verification fixture has {}", |world, args| {
            let db = world.db().clone();
            let mut state = lock_db(&db);
            match args[0].as_str() {
                "a stale revision" => world.request.as_mut().unwrap().expected_revision = 9,
                "a mismatched failed review" => world.request.as_mut().unwrap().review_id = REVIEW,
                "an exhausted verification allowance" => state.reviews.get_mut(&FAILED_REVIEW.to_string()).unwrap()["infrastructure_retries"] = json!(1),
                "an unconfirmed stop" => state.receipts.get_mut(&RETRY_STOP.to_string()).unwrap()["stop_proof"]["scope_stopped"] = json!(false),
                "an altered ancestry witness" => state.reviews.get_mut(&FAILED_REVIEW.to_string()).unwrap()["finish_receipt"]["outcome"]["findings"][0]["actual"] = json!("{}"),
                "no reviewer readiness" => state.readiness.clear(),
                label => return Err(format!("unknown verification fixture {label}")),
            }
            world.baseline = persisted(&state);
            drop(state);
            world.retry();
            Ok(())
        })
        .then("the verification request is rejected with status {} and code {} with no committed effects", |world, args| {
            let status = args[0].parse().map_err(|err| format!("invalid status: {err}"))?;
            let expected = Err(WorkError::rejected(status, args[1].as_str()));
            ensure(world.result.as_ref() == Some(&expected), format!("expected {expected:?}, got {:?}", world.result))?;
            ensure(persisted(&lock_db(world.db())) == world.baseline, "verification rejection must not commit any change")
        });
    let report = verify(FEATURE, &steps).unwrap();
    assert_eq!(report.scenarios, 9);
}

#[path = "reverification.rs"]
mod reverification;
