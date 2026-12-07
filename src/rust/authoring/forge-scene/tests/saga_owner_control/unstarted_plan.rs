use super::*;
use forge_work::workflow_continuation::{UnstartedPlanResume, UNSTARTED_PLAN_NOTE};

const STOPPED_PLAN: Uuid = Uuid::from_u128(1071);
const PLAN_RECEIPT: Uuid = Uuid::from_u128(1072);
const STARTUP_KEY: Uuid = Uuid::from_u128(1073);
const MARKER: &str = "unstarted_plan_workspace_materialized";

#[derive(Default)]
struct Startup {
    incident: Continuation,
    plan: Uuid,
    key: Uuid,
    revision: i64,
    first: Option<Value>,
    result: Option<Result<Value, WorkError>>,
}

impl Startup {
    fn db(&self) -> &SharedDb {
        self.incident.db()
    }

    fn start(&mut self) -> Result<(), String> {
        self.incident.db = Some(incident_rows());
        self.incident.branch = BRANCH.into();
        self.incident.project = PROJECT.into();
        self.incident.key = FIRST_KEY;
        self.incident.note = INCIDENT_NOTE.into();
        self.incident.inspected = Some(self.incident.inspect().map_err(|error| error.to_string())?);
        self.incident.execute();
        let plan = Uuid::parse_str(self.incident.receipt()?["task_id"].as_str().unwrap()).unwrap();
        self.plan = plan;
        self.key = STARTUP_KEY;
        self.revision = 3;
        {
            let mut db = lock_db(self.db());
            let workflow = db
                .workflows
                .get_mut(&native_workflow_id().to_string())
                .unwrap();
            workflow["enabled"] = json!(false);
            workflow["phase"] = json!("escalated");
            workflow["escalation_reason"] = json!("Agent stopped: needs_reconcile");
            let task = db.tasks.get_mut(&plan.to_string()).unwrap();
            task["revision"] = json!(3);
            task["status"] = json!("needs_reconcile");
            task["latest_attempt_id"] = json!(STOPPED_PLAN.to_string());
            let recipe = task["recipe_digest"].clone();
            let base = task["base_revision"].clone();
            let origin = db
                .actions
                .values()
                .find(|row| row["source_key"] == format!("{CONTINUATION_PREFIX}{FIRST_KEY}"))
                .ok_or_else(|| "missing policy incident continuation receipt".to_string())?
                ["action_id"]
                .clone();
            db.attempts.insert(STOPPED_PLAN.to_string(), json!({
                "attempt_id": STOPPED_PLAN.to_string(), "task_id": plan.to_string(), "project_alias": PROJECT,
                "owner_id": "owner", "phase": "stopped", "unit_name": STOP_UNIT,
                "reservation_active": false, "published_at": null, "result_sha256": null,
            }));
            db.receipts.insert(PLAN_RECEIPT.to_string(), json!({
                "receipt_id": PLAN_RECEIPT.to_string(), "task_id": plan.to_string(),
                "project_alias": PROJECT, "owner_id": "owner", "attempt_id": STOPPED_PLAN.to_string(),
                "task_revision": 3, "workspace_digest": WORKSPACE,
                "stop_proof": { "scope_stopped": true, "source": "systemd", "unit_name": STOP_UNIT },
            }));
            record_event(
                &mut db,
                PROJECT,
                plan,
                "needs_reconcile",
                json!({"attempt_id": STOPPED_PLAN.to_string()}),
                &Actor::new(ActorKind::System, "agent-runtime"),
                None,
                None,
                false,
            );
            record_event(
                &mut db,
                PROJECT,
                plan,
                "checkpoint",
                json!({
                    "stage": MARKER, "attempt_id": STOPPED_PLAN.to_string(),
                    "materialized_after_failure": true, "workspace_digest": WORKSPACE,
                    "source_action_id": origin, "reconciliation_receipt_id": PLAN_RECEIPT.to_string(),
                    "recipe_digest": recipe, "base_revision": base,
                }),
                &Actor::new(ActorKind::Operator, "owner"),
                None,
                None,
                false,
            );
        }
        self.incident.capture();
        Ok(())
    }

    fn resume(&mut self) {
        let command = UnstartedPlanResume::new(
            PROJECT,
            self.plan,
            STOPPED_PLAN,
            self.revision,
            PLAN_RECEIPT,
            self.key,
            CURRENT_MAIN,
        )
        .unwrap();
        self.result = Some(
            self.incident
                .provider()
                .resume_unstarted_plan(&store(self.db().clone()), &command),
        );
    }

    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(value)) => Ok(value),
            other => Err(format!(
                "expected a same-Plan resume receipt, got {other:?}"
            )),
        }
    }
}

fn assert_queued(world: &Startup) -> Result<(), String> {
    let receipt = world.receipt()?;
    let db = lock_db(world.db());
    let plan_id = world.plan.to_string();
    let task = &db.tasks[&plan_id];
    let workflow = &db.workflows[&native_workflow_id().to_string()];
    let before = &world.incident.baseline["durable"];
    let action = db
        .actions
        .values()
        .find(|row| row["source_key"] == format!("unstarted-plan-resume:{STOPPED_PLAN}"))
        .ok_or_else(|| "missing durable startup recovery action".to_string())?;
    let events = db.task_events(world.plan);
    let resume = events.last().unwrap();
    let workflow_events = db.task_events(blocked_task_id());
    ensure(
        receipt["task_id"] == plan_id && receipt["base_revision"] == 3 && receipt["revision"] == 4
            && receipt["status"] == "queued" && task["status"] == "queued" && task["revision"] == 4
            && task["mode"] == "plan" && task["workflow_required"] == true
            && task["latest_attempt_id"] == STOPPED_PLAN.to_string() && task["resume_workspace_digest"] == WORKSPACE
            && task["legacy_resume_note"] == UNSTARTED_PLAN_NOTE && task["plan_decision_id"].is_null()
            && workflow["enabled"] == true && workflow["phase"] == "plan"
            && action["status"] == "completed" && action["intent"]["policy"] == "forge-unstarted-plan-resume-v1"
            && action["finish_receipt"]["receipt"] == *receipt
            && db.control_receipts.values().any(|row| row["action"] == "resume" && row["receipt_json"] == *receipt)
            && db.tasks.len() == before["tasks"].as_object().unwrap().len()
            && db.events.len() == before["events"].as_array().unwrap().len()+2
            && resume["kind"] == "resumed" && resume["payload"]["workspace_digest"] == WORKSPACE
            && resume["payload"]["reconciliation_receipt_id"] == PLAN_RECEIPT.to_string()
            && workflow_events.last().unwrap()["payload"]["related_task_id"] == plan_id
            && json!(db.attempts) == before["attempts"]
            && json!(db.receipts) == before["receipts"] && json!(db.reviews) == before["reviews"]
            && json!(db.budgets) == before["budgets"] && json!(db.retry_events) == world.incident.baseline["retry_events"]
            && db.job_notifications == before["notifications"].as_u64().unwrap() as usize + 1,
        "the original stopped Plan must requeue from the exact workspace once, with independent review still required",
    )
}

#[test]
fn native_unstarted_plan_resume_contract() {
    let steps = Steps::<Startup>::new()
        .given(
            "the operator can resume the fresh Plan after a failure before launch",
            |world, _| world.start(),
        )
        .when(
            "the verified materialization evidence is submitted",
            |world, _| {
                world.resume();
                Ok(())
            },
        )
        .when("the operator submits the request with {}", |world, args| {
            {
                let mut db = lock_db(world.db());
                let plan = world.plan.to_string();
                match args[0].as_str() {
                    "a stale task revision" | "an unowned branch" => {}
                    "no original continuation action" => {
                        db.actions.retain(|_, row| {
                            row["source_key"] != format!("{CONTINUATION_PREFIX}{FIRST_KEY}")
                        });
                    }
                    "a second historical attempt" => {
                        let id = Uuid::from_u128(1074).to_string();
                        db.attempts.insert(
                            id.clone(),
                            json!({"attempt_id": id, "task_id": plan, "phase": "stopped"}),
                        );
                    }
                    "a published result" => {
                        db.attempts.get_mut(&STOPPED_PLAN.to_string()).unwrap()["published_at"] =
                            json!(STOPPED_AT)
                    }
                    "a changed stopped unit" => {
                        db.receipts.get_mut(&PLAN_RECEIPT.to_string()).unwrap()["stop_proof"]
                            ["unit_name"] = json!("other.scope")
                    }
                    "no materialization marker" => {
                        db.events.retain(|row| row["payload"]["stage"] != MARKER)
                    }
                    "two materialization markers" => {
                        let marker = db
                            .events
                            .iter()
                            .find(|row| row["payload"]["stage"] == MARKER)
                            .unwrap()["payload"]
                            .clone();
                        record_event(
                            &mut db,
                            PROJECT,
                            world.plan,
                            "checkpoint",
                            marker,
                            &Actor::new(ActorKind::Operator, "owner"),
                            None,
                            None,
                            false,
                        );
                    }
                    "a different materialized workspace" => {
                        db.events
                            .iter_mut()
                            .find(|row| row["payload"]["stage"] == MARKER)
                            .unwrap()["payload"]["workspace_digest"] = json!("f".repeat(64))
                    }
                    "a marker from the worker" => {
                        db.events
                            .iter_mut()
                            .find(|row| row["payload"]["stage"] == MARKER)
                            .unwrap()["payload"]["actor"] =
                            json!({"kind": "system", "id": "agent-runtime"})
                    }
                    "result chunks from the stopped attempt" => {
                        db.attempt_result_chunks
                            .insert(STOPPED_PLAN, vec![json!({"sequence": 1})]);
                    }
                    "an earlier runtime checkpoint" => {
                        record_event(
                            &mut db,
                            PROJECT,
                            world.plan,
                            "checkpoint",
                            json!({"stage": "model_started"}),
                            &Actor::new(ActorKind::System, "agent-runtime"),
                            None,
                            None,
                            false,
                        );
                    }
                    "a changed pinned recipe" => {
                        let digest = json!("f".repeat(64));
                        db.tasks.get_mut(&plan).unwrap()["recipe_digest"] = digest.clone();
                        db.events
                            .iter_mut()
                            .find(|row| row["payload"]["stage"] == MARKER)
                            .unwrap()["payload"]["recipe_digest"] = digest;
                    }
                    "unresolved retry evidence" => {
                        db.retry_events
                            .get_mut(&HISTORICAL_VERDICT.to_string())
                            .unwrap()["status"] = json!("open")
                    }
                    "missing reviewer readiness" => {
                        db.readiness[0]["profiles"].as_array_mut().unwrap().pop();
                    }
                    other => return Err(format!("unexpected startup recovery condition: {other}")),
                }
            }
            if args[0] == "a stale task revision" {
                world.revision = 2;
            }
            if args[0] == "an unowned branch" {
                world.incident.branch = "feature/other".into();
            }
            world.incident.capture();
            world.resume();
            Ok(())
        })
        .when(
            "the resumed Plan request is repeated with {}",
            |world, args| {
                world.resume();
                world.first = Some(world.receipt()?.clone());
                if args[0] == "a changed key" {
                    world.key = SECOND_KEY;
                }
                world.incident.capture();
                world.resume();
                Ok(())
            },
        )
        .then(
            "the same Plan requeues from the attested pristine workspace",
            |world, _| assert_queued(world),
        )
        .then(
            "the saved resume receipt returns with no new effects",
            |world, _| {
                ensure(
                    Some(world.receipt()?) == world.first.as_ref()
                        && world.incident.snapshot() == world.incident.baseline,
                    "replay must preserve the saved Plan and ledger state",
                )
            },
        )
        .then(
            "the Plan resume is rejected with status {} and code {} without effects",
            |world, args| {
                let status = args[0].parse().map_err(|_| "invalid status".to_string())?;
                ensure(
                    world.result.as_ref() == Some(&Err(WorkError::rejected(status, &args[1]))),
                    format!("expected {status} {}, got {:?}", args[1], world.result),
                )?;
                ensure(
                    world.incident.snapshot() == world.incident.baseline,
                    "the stopped Plan must stay unchanged",
                )
            },
        );
    let report = verify(
        include_str!("../../features/saga_unstarted_plan.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 18);
}

#[path = "approved_plan_direction.rs"]
mod approved_plan_direction;
