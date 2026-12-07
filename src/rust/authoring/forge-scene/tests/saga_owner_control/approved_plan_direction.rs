use super::*;
use forge_work::workflow_continuation::ApprovedPlanDirectionResume;

const PLAN_OUTPUT: Uuid = Uuid::from_u128(1081);
const IMPLEMENTATION: Uuid = Uuid::from_u128(1082);
const PLAN_STOP: Uuid = Uuid::from_u128(1083);
const IMPLEMENTATION_STOP: Uuid = Uuid::from_u128(1084);
const APPROVAL: Uuid = Uuid::from_u128(1085);
const LOCAL_REVIEW: Uuid = Uuid::from_u128(1086);
const DECISION: Uuid = Uuid::from_u128(1087);
const DIRECTION_KEY: Uuid = Uuid::from_u128(1088);
const PLAN_BODY: &str =
    "Preserve the historical work and update only the configured queue admission.";
const IMPLEMENTATION_BODY: &str =
    "The inherited planning instruction prevented changes to the candidate.";
const SHUTDOWN: &str = "Worker shutdown requires review before any replacement attempt.";

#[derive(Default)]
struct Direction {
    startup: Startup,
    key: Uuid,
    result: Option<Result<Value, WorkError>>,
    first: Option<Value>,
    no_source: bool,
}

impl Direction {
    fn db(&self) -> &SharedDb {
        self.startup.db()
    }

    fn start(&mut self, no_source: bool) -> Result<(), String> {
        self.startup.start()?;
        self.startup.resume();
        self.startup.receipt()?;
        self.key = DIRECTION_KEY;
        self.no_source = no_source;
        let plan_task = self.startup.plan.to_string();
        let workflow_id = native_workflow_id().to_string();
        let plan_digest = sha256_hex(PLAN_BODY.as_bytes());
        let result_digest = sha256_hex(IMPLEMENTATION_BODY.as_bytes());
        let status = if no_source {
            "awaiting_review"
        } else {
            "needs_reconcile"
        };
        let mut db = lock_db(self.db());
        let workflow = db.workflows.get_mut(&workflow_id).unwrap();
        workflow["enabled"] = json!(false);
        workflow["phase"] = json!("escalated");
        workflow["escalation_reason"] = json!(if no_source {
            "no_source_changes"
        } else {
            "Agent stopped: needs_reconcile"
        });
        let recipe = workflow["snapshot"]["recipes"]["author_implement"].clone();
        let policy_digest = workflow["policy_digest"].clone();
        let task = db.tasks.get_mut(&plan_task).unwrap();
        task["mode"] = json!("implement");
        task["review_required"] = json!(true);
        task["status"] = json!(status);
        task["revision"] = json!(7);
        task["latest_attempt_id"] = json!(IMPLEMENTATION.to_string());
        task["plan_decision_id"] = json!(DECISION.to_string());
        task["pinned_recipe"] = recipe["recipe"].clone();
        task["recipe_digest"] = recipe["digest"].clone();
        let source_base = task["base_revision"].clone();
        db.attempts.get_mut(&STOPPED_PLAN.to_string()).unwrap()["attempt_no"] = json!(1);
        db.attempts.insert(
            PLAN_OUTPUT.to_string(),
            json!({
                "attempt_id": PLAN_OUTPUT.to_string(), "task_id": plan_task, "attempt_no": 2,
                "owner_id": "owner", "project_alias": PROJECT, "phase": "stopped",
                "reservation_active": false, "content": PLAN_BODY, "result_sha256": plan_digest,
                "published_at": REVIEWED_AT,
            }),
        );
        let outcome_digest = "a".repeat(64);
        let mut implementation = json!({
            "attempt_id": IMPLEMENTATION.to_string(), "task_id": plan_task, "attempt_no": 3,
            "owner_id": "owner", "project_alias": PROJECT, "phase": "stopped",
            "reservation_active": false, "legacy_resume_note": UNSTARTED_PLAN_NOTE,
            "pinned_recipe": recipe["recipe"], "recipe_digest": recipe["digest"],
            "published_at": REVIEWED_AT, "unit_name": STOP_UNIT,
        });
        if no_source {
            implementation["content"] = json!(IMPLEMENTATION_BODY);
            implementation["result_sha256"] = json!(result_digest);
        } else {
            implementation["summary"] = json!(SHUTDOWN);
            implementation["outcome"] = json!("needs_reconcile");
            implementation["outcome_digest"] = json!(outcome_digest);
            implementation["publish_receipt"] = json!({
                "status": "needs_reconcile", "outcome": "needs_reconcile", "task_id": plan_task,
                "attempt_id": IMPLEMENTATION.to_string(), "revision": 7, "result": null,
                "outcome_digest": outcome_digest,
            });
        }
        db.attempts
            .insert(IMPLEMENTATION.to_string(), implementation);
        db.plan_decisions.insert(DECISION.to_string(), json!({
            "decision_id": DECISION.to_string(), "task_id": plan_task, "source_revision": 5,
            "decision": "resume", "plan_attempt_id": PLAN_OUTPUT.to_string(), "plan_sha256": plan_digest,
            "agent_profile": PROFILE, "base_revision": source_base,
        }));
        for (receipt, attempt, revision) in [
            (PLAN_STOP, PLAN_OUTPUT, 5),
            (IMPLEMENTATION_STOP, IMPLEMENTATION, 7),
        ] {
            db.receipts.insert(receipt.to_string(), json!({
                "receipt_id": receipt.to_string(), "task_id": plan_task, "attempt_id": attempt.to_string(),
                "owner_id": "owner", "project_alias": PROJECT, "task_revision": revision,
                "workspace_digest": WORKSPACE, "created_at": STOPPED_AT,
                "stop_proof": {"scope_stopped": true, "source": "systemd", "unit_name": STOP_UNIT},
            }));
        }
        let target = json!({
            "version": 1, "target_kind": "plan", "workflow_id": workflow_id,
            "workflow_review_id": APPROVAL.to_string(), "reviewer_task_id": CRITIC_TASK.to_string(),
            "policy_digest": policy_digest, "author_profile": PROFILE, "reviewer_profile": "codex-reviewer",
            "source_task_id": plan_task, "source_attempt_id": PLAN_OUTPUT.to_string(),
            "source_result_sha256": plan_digest, "source_revision": 5, "base_revision": source_base,
            "plan_revision": 1, "plan_decision_id": null, "review_id": null, "candidate_commit": null,
            "gate_manifest_sha256": null, "workspace_digest": null, "integration_base": null,
            "verification": null, "approved_plan": null, "source_text": PLAN_BODY,
            "request_prompt": "Inspect the queue recovery behavior.",
            "acceptance_criteria": "Existing evidence stays readable.", "findings": [],
        }).to_string();
        let target_digest = sha256_hex(target.as_bytes());
        let verdict = json!({
            "version": 1, "target_kind": "plan", "workflow_id": workflow_id,
            "workflow_review_id": APPROVAL.to_string(), "source_task_id": plan_task,
            "source_attempt_id": PLAN_OUTPUT.to_string(), "source_result_sha256": plan_digest,
            "source_revision": 5, "context_sha256": target_digest, "decision": "approve",
            "summary": "The plan keeps its scope and retains the prior evidence.",
            "findings": [], "attested_finding_ids": [],
        })
        .to_string();
        db.workflow_reviews.insert(APPROVAL.to_string(), json!({
            "workflow_review_id": APPROVAL.to_string(), "workflow_id": workflow_id,
            "owner_id": "owner", "project_alias": PROJECT, "target_kind": "plan", "status": "decided",
            "source_task_id": plan_task, "source_attempt_id": PLAN_OUTPUT.to_string(),
            "target_json": target, "target_sha256": target_digest, "verdict_json": verdict,
        }));
        if no_source {
            let verification =
                json!({"cleanup_confirmed": true, "checks_passed": false, "checks": []});
            db.reviews.insert(LOCAL_REVIEW.to_string(), json!({
                "review_id": LOCAL_REVIEW.to_string(), "task_id": plan_task, "owner_id": "owner",
                "project_alias": PROJECT, "attempt_id": IMPLEMENTATION.to_string(), "source_revision": 7,
                "status": "handoff", "reason": "no_source_changes", "phase": "local",
                "plan_decision_id": DECISION.to_string(), "reconciliation_receipt_id": IMPLEMENTATION_STOP.to_string(),
                "workspace_digest": WORKSPACE, "parent_result_sha256": result_digest,
                "finish_token": "original-no-source", "verification": verification,
                "finish_receipt": {"status": "handoff", "review_id": LOCAL_REVIEW.to_string(),
                    "outcome": {"reason": "no_source_changes", "candidate_commit": null, "verification": verification}},
            }));
        }
        drop(db);
        self.startup.incident.capture();
        Ok(())
    }

    fn resume(&mut self) {
        let command = ApprovedPlanDirectionResume::new(
            PROJECT,
            self.startup.plan,
            IMPLEMENTATION,
            7,
            IMPLEMENTATION_STOP,
            self.key,
            CURRENT_MAIN,
        )
        .unwrap();
        self.result = Some(
            self.startup
                .incident
                .provider()
                .resume_approved_plan_direction(&store(self.db().clone()), &command),
        );
    }

    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(receipt)) => Ok(receipt),
            other => Err(format!(
                "expected an approved implementation resume, got {other:?}"
            )),
        }
    }
}

fn assert_resumed(world: &Direction) -> Result<(), String> {
    let receipt = world.receipt()?;
    let db = lock_db(world.db());
    let plan = world.startup.plan.to_string();
    let task = &db.tasks[&plan];
    let baseline = &world.startup.incident.baseline;
    let prior = &baseline["durable"];
    let workflow = &db.workflows[&native_workflow_id().to_string()];
    let event_id = receipt["retry_event_id"].as_str().unwrap();
    let event = &db.retry_events[event_id];
    let action = db
        .actions
        .values()
        .find(|row| row["source_key"] == format!("approved-plan-direction:{IMPLEMENTATION}"))
        .ok_or_else(|| "missing immutable implementation retry action".to_string())?;
    let last = db.task_events(world.startup.plan).last().cloned().unwrap();
    ensure(
        receipt["task_id"] == plan && receipt["status"] == "queued"
            && receipt["base_revision"] == 7 && receipt["revision"] == 8
            && receipt["plan_decision_id"] == DECISION.to_string()
            && receipt["source_attempt_id"] == IMPLEMENTATION.to_string()
            && receipt["review_id"] == json!(world.no_source.then(|| LOCAL_REVIEW.to_string()))
            && receipt["reconciliation_receipt_id"] == IMPLEMENTATION_STOP.to_string()
            && receipt["retained_plan_revisions"] == workflow["plan_revisions"]
            && receipt["retry_charge"]["used"] == 1 && receipt["retry_charge"]["status"] == "open"
            && event["kind"] == "feedback_delivery" && event["status"] == "open"
            && event["source_id"] == IMPLEMENTATION.to_string() && event["phase_id"] == "approved-plan-direction"
            && task["status"] == "queued" && task["mode"] == "implement" && task["revision"] == 8
            && task["plan_decision_id"] == DECISION.to_string() && task["review_required"] == true
            && task["latest_attempt_id"] == IMPLEMENTATION.to_string()
            && task["resume_workspace_digest"] == WORKSPACE
            && task["legacy_resume_note"].as_str().is_some_and(|note| note.contains("saved independently approved Plan"))
            && workflow["enabled"] == true && workflow["phase"] == "implement"
            && action["finish_receipt"]["receipt"] == *receipt
            && last["kind"] == "resumed" && last["payload"]["workspace_digest"] == WORKSPACE
            && json!(db.attempts) == prior["attempts"] && json!(db.receipts) == prior["receipts"]
            && json!(db.reviews) == prior["reviews"] && json!(db.workflow_reviews) == prior["workflow_reviews"]
            && json!(db.plan_decisions) == baseline["plan_decisions"] && json!(db.budgets) == prior["budgets"]
            && db.retry_events.len() == 2
            && db.retry_events[&HISTORICAL_VERDICT.to_string()] == baseline["retry_events"][HISTORICAL_VERDICT.to_string()]
            && db.job_notifications == prior["notifications"].as_u64().unwrap() as usize + 1,
        "the first implementation requeues once with its approved Plan, source evidence and independent review intact",
    )
}

#[test]
fn native_approved_plan_direction_contract() {
    let steps = Steps::<Direction>::new()
        .given("an approved implementation can recover from stale Plan direction after a no-source review", |world, _| world.start(true))
        .given("an approved implementation can recover from stale Plan direction after a shutdown receipt", |world, _| world.start(false))
        .when("the operator authorizes the implementation retry", |world, _| {
            world.resume();
            Ok(())
        })
        .when("the same implementation retry is repeated with {}", |world, args| {
            world.resume();
            world.first = Some(world.receipt()?.clone());
            if args[0] == "a changed key" {
                world.key = SECOND_KEY;
            }
            world.startup.incident.capture();
            world.resume();
            Ok(())
        })
        .when("the operator requests the retry with {}", |world, args| {
            {
                let mut db = lock_db(world.db());
                match args[0].as_str() {
                    "no startup recovery receipt" => db.actions.retain(|_, row| !row["source_key"].as_str()
                        .is_some_and(|key| key.starts_with("unstarted-plan-resume:"))),
                    "no approved historical Plan" => { db.plan_decisions.remove(&DECISION.to_string()); }
                    "a changed historical Plan digest" => db.attempts.get_mut(&PLAN_OUTPUT.to_string())
                        .unwrap()["result_sha256"] = json!("f".repeat(64)),
                    "no independent approval" => db.workflow_reviews.get_mut(&APPROVAL.to_string())
                        .unwrap()["status"] = json!("escalated"),
                    "an invalid independent verdict" => db.workflow_reviews.get_mut(&APPROVAL.to_string())
                        .unwrap()["verdict_json"] = json!("{}"),
                    "no approved Plan workspace receipt" => { db.receipts.remove(&PLAN_STOP.to_string()); }
                    "a different stopped implementation workspace" => db.receipts.get_mut(&IMPLEMENTATION_STOP.to_string())
                        .unwrap()["workspace_digest"] = json!("f".repeat(64)),
                    "unconfirmed local cleanup" => db.reviews.get_mut(&LOCAL_REVIEW.to_string())
                        .unwrap()["verification"]["cleanup_confirmed"] = json!(false),
                    "a changed no-source result" => db.reviews.get_mut(&LOCAL_REVIEW.to_string())
                        .unwrap()["parent_result_sha256"] = json!("f".repeat(64)),
                    "an incorrect shutdown summary" => db.attempts.get_mut(&IMPLEMENTATION.to_string())
                        .unwrap()["summary"] = json!("Another failure"),
                    "a stale shutdown receipt" => db.attempts.get_mut(&IMPLEMENTATION.to_string())
                        .unwrap()["publish_receipt"]["revision"] = json!(6),
                    "historical result chunks" => {
                        db.attempt_result_chunks.insert(IMPLEMENTATION, vec![json!({"sequence": 1})]);
                    }
                    "a retained publication" => {
                        db.publications.insert("under-reconciliation".into(),
                            json!({"task_id": world.startup.plan.to_string(), "status": "completed"}));
                    }
                    "unresolved feedback evidence" => db.retry_events.get_mut(&HISTORICAL_VERDICT.to_string())
                        .unwrap()["status"] = json!("open"),
                    "no ready reviewer" => { db.readiness[0]["profiles"].as_array_mut().unwrap().pop(); }
                    other => return Err(format!("unrecognized approved Plan recovery case: {other}")),
                }
            }
            world.startup.incident.capture();
            world.resume();
            Ok(())
        })
        .then("the same implementation queues with its approved Plan and one new recovery charge", |world, _| assert_resumed(world))
        .then("the saved implementation receipt returns without another charge", |world, _| {
            ensure(Some(world.receipt()?) == world.first.as_ref()
                && world.startup.incident.snapshot() == world.startup.incident.baseline,
                "exact replay must have no duplicate persistent effects")
        })
        .then("the implementation retry is rejected with status {} and code {} without effects", |world, args| {
            let status = args[0].parse().map_err(|_| "invalid status".to_string())?;
            ensure(world.result.as_ref() == Some(&Err(WorkError::rejected(status, &args[1]))),
                format!("expected {status} {}, got {:?}", args[1], world.result))?;
            ensure(world.startup.incident.snapshot() == world.startup.incident.baseline,
                "a rejected implementation retry must preserve the original workflow and retry events")
        });
    let report = verify(
        include_str!("../../features/saga_approved_plan_direction.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 19);
}
