#[path = "superseding_review.rs"]
mod superseding_review;

#[path = "native_ci_recovery.rs"]
mod native_ci_recovery;

use super::*;

#[path = "policy_incident.rs"]
mod policy_incident;
use forge_work::owner_control::{owner_source_key, OwnerControlProvider, OWNER_CODE_FOLLOWUP};
use forge_work::reviewer_correction::ReviewerCorrectionResume;
use saga_harness::{lock_db, SagaDb};
use std::rc::Rc;

const FEATURE: &str = include_str!("../../features/saga_owner_continuation.feature");
const AUTHOR_ATTEMPT: Uuid = Uuid::from_u128(704);
const REVIEW: Uuid = Uuid::from_u128(705);
const PEER: Uuid = Uuid::from_u128(706);
const CRITIC_TASK: Uuid = Uuid::from_u128(707);
const CRITIC_ATTEMPT: Uuid = Uuid::from_u128(708);
const PLAN: Uuid = Uuid::from_u128(709);
const PLAN_TASK: Uuid = Uuid::from_u128(710);
const PLAN_ATTEMPT: Uuid = Uuid::from_u128(711);
const STOP_RECEIPT: Uuid = Uuid::from_u128(712);
const PEER_ACTION: Uuid = Uuid::from_u128(713);
const INITIAL_RECEIPT: Uuid = Uuid::from_u128(714);
const WORKSPACE: &str = "7171717171717171717171717171717171717171717171717171717171717171";
const CANDIDATE_WORKSPACE: &str =
    "8282828282828282828282828282828282828282828282828282828282828282";
const SOURCE: &str = "Candidate changes uploaded for independent review.";
const APPROVED_PLAN: &str = "Make candidate selection preserve the exact source revision.";
const STOP_UNIT: &str = "forge-author-fixture.scope";
const REVIEWED_AT: &str = "2026-11-27T01:00:00+00:00";
const STOPPED_AT: &str = "2026-11-27T01:01:00+00:00";

fn repair_policy() -> Value {
    json!({
        "version": "forge-repair-v1", "max_rounds": 2, "max_stagnant_rounds": 1,
        "max_infrastructure_retries": 1, "required_hosted_checks": ["cargo-test"],
    })
}

fn seed() -> SharedDb {
    let db = shared_db();
    let native = World {
        db: Some(db.clone()),
        ..World::default()
    };
    native.seed_blocked();
    let mut state = lock_db(&db);
    let workflow = native_workflow_id();
    let author = blocked_task_id();
    let task_id = author.to_string();
    let mut snapshot = native_snapshot();
    snapshot["repair_policy"] = repair_policy();
    for key in ["author_plan", "author_implement", "reviewer_review"] {
        snapshot["recipes"][key]["digest"] =
            json!(sha256_canonical(&snapshot["recipes"][key]["recipe"]));
    }
    snapshot.as_object_mut().unwrap().remove("policy_digest");
    snapshot["policy_digest"] = json!(sha256_canonical(&snapshot));
    let author_recipe = &snapshot["recipes"]["author_implement"];
    let critic_recipe = &snapshot["recipes"]["reviewer_review"];
    let row = state.workflows.get_mut(&workflow.to_string()).unwrap();
    row["enabled"] = json!(false);
    row["phase"] = json!("escalated");
    row["escalation_reason"] = json!("repair_budget_exhausted");
    row["snapshot"] = snapshot.clone();
    row["policy_digest"] = snapshot["policy_digest"].clone();
    let source_sha256 = sha256_hex(SOURCE.as_bytes());
    let plan_sha256 = sha256_hex(APPROVED_PLAN.as_bytes());
    let base = "1".repeat(40);
    let head = "2".repeat(40);
    let gate = "3".repeat(64);

    state.tasks.insert(task_id.clone(), json!({
        "id": author.to_string(), "workflow_id": workflow.to_string(), "root_task_id": author.to_string(), "owner_id": "owner",
        "project_alias": PROJECT, "mode": "implement", "status": "awaiting_review", "revision": 7,
        "workflow_required": true, "agent_profile": "agy-author", "auto_repair": true,
        "base_revision": base, "latest_attempt_id": AUTHOR_ATTEMPT.to_string(), "plan_decision_id": PLAN.to_string(),
        "pinned_recipe": author_recipe["recipe"], "recipe_digest": author_recipe["digest"],
    }));
    state.tasks.insert(CRITIC_TASK.to_string(), json!({
        "id": CRITIC_TASK.to_string(), "workflow_id": workflow.to_string(), "workflow_review_id": PEER.to_string(), "owner_id": "owner",
        "project_alias": PROJECT, "mode": "review", "status": "completed", "accepted_at": REVIEWED_AT,
        "agent_profile": "codex-reviewer", "latest_attempt_id": CRITIC_ATTEMPT.to_string(),
        "pinned_recipe": critic_recipe["recipe"], "recipe_digest": critic_recipe["digest"],
    }));
    let checks = ["make-ci", "browser-acceptance", "agent-runner-tests"].map(|id| {
        json!({
            "check_id": id.to_string(), "status": "passed", "head_sha": head
        })
    });
    let target_checks =
        json!({"checks_passed": true, "toolchain": "rustc fixture", "checks": checks});
    let target = json!({
        "version": 1, "target_kind": "code", "workflow_id": workflow.to_string(), "workflow_review_id": PEER.to_string(),
        "reviewer_task_id": CRITIC_TASK.to_string(), "policy_digest": snapshot["policy_digest"],
        "author_profile": "agy-author", "reviewer_profile": "codex-reviewer",
        "source_task_id": author.to_string(), "source_attempt_id": AUTHOR_ATTEMPT.to_string(),
        "source_result_sha256": source_sha256, "source_revision": 7, "base_revision": head,
        "plan_revision": 0, "plan_decision_id": PLAN.to_string(), "review_id": REVIEW.to_string(),
        "candidate_commit": head, "gate_manifest_sha256": gate, "workspace_digest": CANDIDATE_WORKSPACE,
        "integration_base": base, "source_text": SOURCE, "request_prompt": "Repair the candidate selection",
        "acceptance_criteria": "Retain exact source identity", "findings": [], "verification": target_checks,
        "approved_plan": {"attempt_id": PLAN_ATTEMPT.to_string(), "sha256": plan_sha256, "content": APPROVED_PLAN},
    }).to_string();
    let target_hash = sha256_hex(target.as_bytes());
    let verdict = json!({
        "version": 1, "target_kind": "code", "workflow_id": workflow.to_string(), "workflow_review_id": PEER.to_string(),
        "source_task_id": author.to_string(), "source_attempt_id": AUTHOR_ATTEMPT.to_string(), "source_result_sha256": source_sha256,
        "source_revision": 7, "context_sha256": target_hash, "decision": "revise",
        "summary": "The candidate needs one correction.", "attested_finding_ids": [],
        "findings": [{"finding_id": "revision-check", "category": "source", "summary": "Compare the stored revision."}],
    }).to_string();
    let verdict_hash = sha256_hex(verdict.as_bytes());
    let mut verification = target_checks;
    verification["cleanup_confirmed"] = json!(true);
    verification["integration_base"] = json!(base);
    verification["candidate_workspace_digest"] = json!(CANDIDATE_WORKSPACE);
    state.reviews.insert(REVIEW.to_string(), json!({
        "review_id": REVIEW.to_string(), "review_no": 2, "task_id": author.to_string(), "owner_id": "owner", "project_alias": PROJECT,
        "attempt_id": AUTHOR_ATTEMPT.to_string(), "source_revision": 7, "status": "awaiting_review",
        "base_revision": base, "plan_decision_id": PLAN.to_string(), "verification": verification,
        "candidate_commit": head, "gate_manifest_sha256": gate, "parent_result_sha256": source_sha256,
        "workspace_digest": WORKSPACE, "reconciliation_receipt_id": INITIAL_RECEIPT.to_string(),
        "findings": [], "round": 2, "stagnant_rounds": 0, "infrastructure_retries": 0,
    }));
    state.workflow_reviews.insert(PEER.to_string(), json!({
        "workflow_id": workflow.to_string(), "workflow_review_id": PEER.to_string(), "source_review_id": REVIEW.to_string(),
        "source_task_id": author.to_string(), "source_attempt_id": AUTHOR_ATTEMPT.to_string(), "source_revision": 7,
        "source_result_sha256": source_sha256, "reviewer_task_id": CRITIC_TASK.to_string(),
        "reviewer_attempt_id": CRITIC_ATTEMPT.to_string(), "reviewer_result_sha256": verdict_hash,
        "target_kind": "code", "status": "decided", "created_at": REVIEWED_AT, "updated_at": REVIEWED_AT,
        "target_json": target, "target_sha256": target_hash, "verdict_json": verdict, "verdict_sha256": verdict_hash,
        "candidate_commit": head, "gate_manifest_sha256": gate,
    }));
    state.actions.insert(PEER_ACTION.to_string(), json!({
        "action_id": PEER_ACTION.to_string(), "workflow_id": workflow.to_string(), "workflow_review_id": PEER.to_string(),
        "project_alias": PROJECT, "owner_id": "owner", "kind": "decide", "status": "completed",
        "finish_token": "completed-review",
        "finish_receipt": {"status": "escalated", "reason": "repair_budget_exhausted",
            "review_id": REVIEW.to_string(), "workflow_id": workflow.to_string(), "workflow_review_id": PEER.to_string(),
            "budget": {"repair_rounds": 2, "max_rounds": 2, "stagnant_rounds": 0, "max_stagnant_rounds": 1}
        },
    }));
    state.attempts.insert(AUTHOR_ATTEMPT.to_string(), json!({
        "attempt_id": AUTHOR_ATTEMPT.to_string(), "task_id": author.to_string(), "unit_name": STOP_UNIT, "phase": "stopped",
        "reservation_active": false, "published_at": REVIEWED_AT, "result_sha256": source_sha256,
        "recipe_digest": author_recipe["digest"], "pinned_recipe": author_recipe["recipe"], "content": SOURCE,
    }));
    state.attempts.insert(CRITIC_ATTEMPT.to_string(), json!({
        "attempt_id": CRITIC_ATTEMPT.to_string(), "task_id": CRITIC_TASK.to_string(), "workflow_id": workflow.to_string(), "workflow_review_id": PEER.to_string(),
        "owner_id": "owner", "project_alias": PROJECT, "review_target_sha256": target_hash, "content": verdict,
        "pinned_recipe": critic_recipe["recipe"], "recipe_digest": critic_recipe["digest"], "result_sha256": verdict_hash,
    }));
    state.attempts.insert(PLAN_ATTEMPT.to_string(), json!({
        "attempt_id": PLAN_ATTEMPT.to_string(), "task_id": PLAN_TASK.to_string(), "result_sha256": plan_sha256, "content": APPROVED_PLAN,
    }));
    state.plan_decisions.insert(
        PLAN.to_string(),
        json!({
            "decision_id": PLAN.to_string(), "task_id": PLAN_TASK.to_string(), "plan_attempt_id": PLAN_ATTEMPT.to_string(),
            "decision": "resume", "plan_sha256": plan_sha256,
        }),
    );
    state.receipts.insert(STOP_RECEIPT.to_string(), json!({
        "receipt_id": STOP_RECEIPT.to_string(), "task_id": author.to_string(), "attempt_id": AUTHOR_ATTEMPT.to_string(),
        "task_revision": 7, "workspace_digest": WORKSPACE, "created_at": STOPPED_AT,
        "stop_proof": {"checked_at": STOPPED_AT, "scope_stopped": true, "source": "systemd", "unit_name": STOP_UNIT},
    }));
    state.budgets.insert(
        task_id,
        json!({
            "policy": snapshot["repair_policy"], "repair_rounds": 2, "stagnant_rounds": 0,
        }),
    );
    state.readiness = vec![json!({
        "projects": [PROJECT], "profiles": [
            {"alias": "agy-author", "backend": "antigravity", "model": "gemini-primary", "modes": ["implement"]},
            {"alias": "codex-reviewer", "backend": "antigravity", "model": "gemini-primary", "modes": ["review"]},
        ],
    })];
    state.owner_capability = Some(json!({
        "policy": "forge-owner-code-resume-v1", "schema_version": 26,
        "migration": "coding_owner_continuation", "same_task": true, "repair_fenced": true,
    }));
    drop(state);
    db
}

fn command() -> ReviewerCorrectionResume {
    ReviewerCorrectionResume {
        project_alias: PROJECT.into(),
        task_id: blocked_task_id(),
        expected_revision: 7,
        agent_profile: "agy-author".into(),
        reconciliation_receipt_id: STOP_RECEIPT,
        idempotency_key: "owner-resume-001".into(),
        note: "Apply the reviewed correction.".into(),
    }
}

fn provider(db: SharedDb) -> OwnerControlProvider {
    let native = World {
        db: Some(db),
        ..World::default()
    };
    OwnerControlProvider::new(
        Rc::new(native.native_store_with_repair_policy(repair_policy())),
        None,
    )
}

fn persisted(state: &SagaDb) -> Value {
    json!({
        "tasks": state.tasks, "reviews": state.reviews, "workflows": state.workflows,
        "actions": state.actions, "feedback": state.feedback, "receipts": state.receipts,
        "control_receipts": state.control_receipts, "events": state.events, "budgets": state.budgets,
        "attempts": state.attempts, "workflow_reviews": state.workflow_reviews,
        "assignments": state.assignments, "notifications": state.job_notifications,
    })
}

#[derive(Default)]
struct Continuation {
    db: Option<SharedDb>,
    baseline: Value,
    result: Option<Result<Option<Value>, WorkError>>,
    first_receipt: Option<Value>,
    request: Option<ReviewerCorrectionResume>,
}

impl Continuation {
    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }
    fn authorize(&mut self) {
        let request = self.request.as_ref().unwrap();
        self.result = Some(provider(self.db().clone()).resume(request));
    }
    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(Some(receipt))) => Ok(receipt),
            result => Err(format!(
                "expected an owner continuation receipt, got {result:?}"
            )),
        }
    }
    fn accepted_before_replay(&mut self) -> Result<(), String> {
        self.authorize();
        self.first_receipt = Some(self.receipt()?.clone());
        let snapshot = persisted(&lock_db(self.db()));
        self.baseline = snapshot;
        Ok(())
    }
}

#[test]
fn native_owner_continuation_contract() {
    let steps = Steps::<Continuation>::new()
        .given("the owner can authorize a source-bound continuation after the repair budget is spent", |world, _| {
            world.db = Some(seed());
            world.request = Some(command());
            let snapshot = persisted(&lock_db(world.db()));
            world.baseline = snapshot;
            Ok(())
        })
        .when("the owner authorizes the continuation", |world, _| {
            world.authorize();
            Ok(())
        })
        .then("the same task is queued at the next revision with retained source feedback", |world, _| {
            let receipt = world.receipt()?;
            let state = lock_db(world.db());
            let task_id = blocked_task_id().to_string();
            let task = &state.tasks[&task_id];
            let workflow = &state.workflows[&native_workflow_id().to_string()];
            let feedback_id = task["feedback_id"].as_str().ok_or("task is missing feedback")?;
            let feedback = &state.feedback[feedback_id];
            let raw = feedback["feedback_json"].as_str().ok_or("feedback JSON is missing")?;
            let document: Value = serde_json::from_str(raw).map_err(|err| err.to_string())?;
            ensure(
                state.tasks.len() == world.baseline["tasks"].as_object().unwrap().len()
                    && receipt["task_id"] == task_id && receipt["base_revision"] == 7
                    && receipt["revision"] == 8 && receipt["status"] == "queued"
                    && task["revision"] == 8 && task["status"] == "queued"
                    && task["latest_attempt_id"] == AUTHOR_ATTEMPT.to_string()
                    && task["resume_workspace_digest"] == WORKSPACE
                    && task["feedback_sha256"] == sha256_hex(raw.as_bytes())
                    && task["feedback_sha256"] == feedback["feedback_sha256"]
                    && task["auto_repair"] == false
                    && workflow["enabled"] == true && workflow["phase"] == "implement"
                    && document["task_id"] == task_id && document["plan_decision_id"] == PLAN.to_string()
                    && document["workspace_digest"] == WORKSPACE
                    && document["workspace_digest_kind"] == "native_receipt"
                    && document["findings"][0]["finding_id"] == "revision-check",
                "expected one queued revision preserving the source, approved plan and feedback digest",
            )
        })
        .then("the owner action and control receipt preserve the spent allowance", |world, _| {
            let receipt = world.receipt()?;
            let state = lock_db(world.db());
            let action = state.actions.values().find(|row| row["source_key"] == owner_source_key(native_workflow_id()))
                .ok_or("missing owner action")?;
            let control = state.control_receipts.values().next().ok_or("missing control receipt")?;
            let event = state.events.last().ok_or("missing resumed event")?;
            ensure(
                action["status"] == "completed" && action["intent"]["review_id"] == REVIEW.to_string()
                    && action["finish_receipt"]["receipt"] == *receipt && control["receipt_json"] == *receipt
                    && action["intent"]["repair_rounds"] == 2 && event["payload"]["spent_budget"]["repair_rounds"] == 2
                    && event["event_kind"] == "resumed" && event["actor_kind"] == "operator"
                    && state.job_notifications == 1 && json!(state.budgets) == world.baseline["budgets"]
                    && state.reviews[&REVIEW.to_string()]["status"] == "repair",
                "expected a single durable action, control receipt and notification without replenishing budget",
            )
        })
        .when("the same owner request is sent twice", |world, _| {
            world.accepted_before_replay()?;
            world.authorize();
            Ok(())
        })
        .then("the stored receipt is returned without duplicate writes or notifications", |world, _| {
            ensure(world.first_receipt.as_ref() == Some(world.receipt()?)
                && persisted(&lock_db(world.db())) == world.baseline,
                "replay must return the saved receipt without any second transition")
        })
        .when("the completed action has lost its finish receipt before replay", |world, _| {
            world.accepted_before_replay()?;
            {
                let db = world.db().clone();
                let mut state = lock_db(&db);
                state.actions.values_mut().find(|row| row["source_key"] == owner_source_key(native_workflow_id())).unwrap()["finish_receipt"] = Value::Null;
                world.baseline = persisted(&state);
            }
            world.authorize();
            Ok(())
        })
        .when("the source fixture has {}", |world, args| {
            let db = world.db().clone();
            let mut state = lock_db(&db);
            match args[0].as_str() {
                "a stale revision" => world.request.as_mut().unwrap().expected_revision = 6,
                "a non-escalated workflow" => state.workflows.get_mut(&native_workflow_id().to_string()).unwrap()["phase"] = json!("implement"),
                "a mismatched author attempt" => state.reviews.get_mut(&REVIEW.to_string()).unwrap()["attempt_id"] = json!(CRITIC_ATTEMPT.to_string()),
                "a mismatched critic target" => state.attempts.get_mut(&CRITIC_ATTEMPT.to_string()).unwrap()["review_target_sha256"] = json!("4".repeat(64)),
                "an invalid approved plan digest" => state.plan_decisions.get_mut(&PLAN.to_string()).unwrap()["plan_sha256"] = json!("5".repeat(64)),
                "a missing owner capability" => state.owner_capability = None,
                "no matching readiness" => state.readiness.clear(),
                "a full project queue" => {
                    for index in 0..8u128 {
                        let id = Uuid::from_u128(8000 + index);
                        state.tasks.insert(id.to_string(), json!({"id": id.to_string(), "project_alias": PROJECT, "status": "queued"}));
                    }
                }
                "an orphaned follow-up" | "a conflicting follow-up replay" => {
                    let orphan = args[0] == "an orphaned follow-up";
                    let id = Uuid::from_u128(799);
                    let saved_key = if orphan {"another-request"} else {"owner-resume-001"};
                    state.actions.insert(id.to_string(), json!({
                        "action_id": id.to_string(), "workflow_id": native_workflow_id().to_string(), "owner_id": "owner", "project_alias": PROJECT,
                        "kind": "decide", "source_key": forge_work::owner_control::followup_source_key(native_workflow_id(), PEER),
                        "status": "completed", "intent": {"policy": OWNER_CODE_FOLLOWUP, "request": {
                            "task_id": blocked_task_id().to_string(), "idempotency_key": saved_key, "note": "Prior request",
                        }}, "finish_receipt": {"status": "owner_continued"},
                    }));
                }
                label => return Err(format!("unknown continuation fixture {label}")),
            }
            world.baseline = persisted(&state);
            drop(state);
            world.authorize();
            Ok(())
        })
        .then("the owner request is rejected with status {} and code {} with no committed effects", |world, args| {
            let status = args[0].parse().map_err(|err| format!("invalid status: {err}"))?;
            let expected = Err(WorkError::rejected(status, args[1].as_str()));
            ensure(world.result.as_ref() == Some(&expected), format!("expected {expected:?}, got {:?}", world.result))?;
            ensure(persisted(&lock_db(world.db())) == world.baseline,
                "rejection must leave the workflow, task, proofs, budgets, receipts and notifications unchanged")
        });
    let report = verify(FEATURE, &steps).unwrap();
    assert_eq!(report.scenarios, 13);
}

#[path = "verification.rs"]
mod verification;

#[path = "followup.rs"]
mod followup;

#[path = "reviewer_correction.rs"]
mod reviewer_correction;

#[path = "feedback_recovery.rs"]
mod feedback_recovery;
