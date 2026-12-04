use super::*;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::workflow_continuation::{
    PolicyIncidentContinuation, RetryEvidencePort, WorkflowContinuation, CONTINUATION_POLICY,
    CONTINUATION_PREFIX, INCIDENT,
};
use saga_harness::record_event;

const PROFILE: &str = "codex-author";
const BRANCH: &str = "feature/codex";
const HISTORICAL_VERDICT: Uuid = Uuid::from_u128(1021);
const HISTORICAL_STOP: Uuid = Uuid::from_u128(1022);
const FIRST_KEY: Uuid = Uuid::from_u128(1023);
const SECOND_KEY: Uuid = Uuid::from_u128(1024);
const CURRENT_MAIN: &str = "9191919191919191919191919191919191919191";
const INCIDENT_NOTE: &str = "Use the current delegation while preserving the prior workspace.";

fn continuation_config() -> CoordinatorConfig {
    let profiles = [PROFILE, "codex-reviewer"]
        .into_iter()
        .map(|alias| {
            (
                alias.to_string(),
                CatalogProfile {
                    execution_enabled: true,
                    backend: "antigravity".into(),
                    model: "gemini-primary".into(),
                    backup_models: Vec::new(),
                    quota_handoff_profile: None,
                },
            )
        })
        .collect();
    CoordinatorConfig {
        owner: "owner".into(),
        allowed_projects: vec![PROJECT.into()],
        allowed_modes: ["plan", "review", "implement"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        max_pending: 8,
        profiles,
        project_workflows: vec![(
            PROJECT.into(),
            ProjectWorkflowPolicy::new(PROFILE, "codex-reviewer", 3, false).unwrap(),
        )],
        repair_policy: repair_policy(),
        workflow_policy_compatibility: "forge-autonomy-v1".into(),
    }
}

fn store(db: SharedDb) -> WorkflowStore {
    let config = continuation_config();
    let catalog = ResolvingCatalog {
        profiles: config.profiles.clone(),
    };
    WorkflowStore::new(
        config,
        Box::new(catalog),
        Box::new(SagaTxFactory { db }),
        Box::new(SagaDecisions),
        Box::new(native_matcher),
        true,
    )
}

fn incident_rows() -> SharedDb {
    let db = seed();
    let config = continuation_config();
    let catalog = ResolvingCatalog {
        profiles: config.profiles.clone(),
    };
    let snapshot = config.project_workflows[0]
        .1
        .snapshot(&catalog, &config.repair_policy, &native_matcher)
        .unwrap();
    let mut state = lock_db(&db);
    state.workflow_tx_owner = Some("owner".into());
    let workflow = state
        .workflows
        .get_mut(&native_workflow_id().to_string())
        .unwrap();
    workflow["escalation_reason"] = json!(INCIDENT);
    workflow["plan_revisions"] = json!(1);
    workflow["snapshot"] = snapshot.clone();
    workflow["policy_digest"] = snapshot["policy_digest"].clone();
    let root = state.tasks.get_mut(&blocked_task_id().to_string()).unwrap();
    root["agent_profile"] = json!(PROFILE);
    root["title"] = json!("Preserve task source history");
    root["prompt"] = json!("Inspect the queue recovery behavior.");
    root["acceptance_criteria"] = json!("Existing evidence stays readable.");
    root["review_required"] = json!(true);
    root["status"] = json!("cancelled");
    root["cancelled_at"] = json!(STOPPED_AT);
    let author = state.attempts.get_mut(&AUTHOR_ATTEMPT.to_string()).unwrap();
    author["owner_id"] = json!("owner");
    author["project_alias"] = json!(PROJECT);
    let critic = state.attempts.get_mut(&CRITIC_ATTEMPT.to_string()).unwrap();
    critic["phase"] = json!("stopped");
    critic["reservation_active"] = json!(false);
    let receipt = state.receipts.get_mut(&STOP_RECEIPT.to_string()).unwrap();
    receipt["owner_id"] = json!("owner");
    receipt["project_alias"] = json!(PROJECT);
    state.receipts.insert(HISTORICAL_STOP.to_string(), json!({
        "receipt_id": HISTORICAL_STOP.to_string(), "owner_id": "owner", "project_alias": PROJECT,
        "task_id": CRITIC_TASK.to_string(), "attempt_id": CRITIC_ATTEMPT.to_string(),
        "created_at": STOPPED_AT, "stop_proof": {"scope_stopped": true, "source": "systemd"},
    }));
    state.retry_events.insert(HISTORICAL_VERDICT.to_string(), json!({
        "event_id": HISTORICAL_VERDICT.to_string(), "owner_id": "owner", "project_alias": PROJECT,
        "scope_id": native_workflow_id().to_string(), "kind": "review",
        "status": "resolved", "used": 2, "attempt_limit": 20,
    }));
    state.main_head = Some(CURRENT_MAIN.into());
    state.readiness[0]["profiles"][0]["alias"] = json!(PROFILE);
    state.readiness[0]["profiles"][0]["modes"] = json!(["plan", "implement"]);
    record_event(
        &mut state,
        PROJECT,
        blocked_task_id(),
        "cancelled",
        json!({}),
        &Actor::new(ActorKind::System, "forge-coordinator"),
        Some("workflow_cancelled"),
        Some(INCIDENT),
        false,
    );
    drop(state);
    db
}

struct Evidence(SharedDb);

impl RetryEvidencePort for Evidence {
    fn read(&self, owner: &str, project: &str, workflow: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(lock_db(&self.0)
            .retry_events
            .values()
            .filter(|row| {
                row["owner_id"] == owner
                    && row["project_alias"] == project
                    && row["scope_id"] == workflow.to_string()
            })
            .cloned()
            .collect())
    }
}

#[derive(Default)]
struct Continuation {
    db: Option<SharedDb>,
    baseline: Value,
    inspected: Option<Value>,
    result: Option<Result<Value, WorkError>>,
    first: Option<Value>,
    branch: String,
    project: String,
    key: Uuid,
    note: String,
}

impl Continuation {
    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }

    fn snapshot(&self) -> Value {
        let db = lock_db(self.db());
        json!({
            "durable": persisted(&db), "retry_events": db.retry_events,
            "plan_decisions": db.plan_decisions, "publications": db.publications,
        })
    }

    fn capture(&mut self) {
        self.baseline = self.snapshot();
    }

    fn provider(&self) -> WorkflowContinuation {
        WorkflowContinuation::new(
            Box::new(Evidence(self.db().clone())),
            vec![(PROFILE.into(), self.branch.clone())],
        )
    }

    fn inspect(&self) -> Result<Value, WorkError> {
        self.provider().inspect(
            &store(self.db().clone()),
            &self.project,
            native_workflow_id(),
        )
    }

    fn execute(&mut self) {
        let command = PolicyIncidentContinuation::new(
            &self.project,
            native_workflow_id(),
            self.inspected.as_ref().unwrap()["source_sha256"]
                .as_str()
                .unwrap(),
            self.key,
            &self.note,
        )
        .unwrap();
        self.result = Some(self.provider().execute(&store(self.db().clone()), &command));
    }

    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(receipt)) => Ok(receipt),
            other => Err(format!(
                "expected a queued continuation receipt, got {other:?}"
            )),
        }
    }
}

fn queued(world: &Continuation) -> Result<(), String> {
    let receipt = world.receipt()?;
    let id = receipt["task_id"].as_str().unwrap();
    let state = lock_db(world.db());
    let task = state
        .tasks
        .get(id)
        .ok_or_else(|| "the fresh Plan task was not stored".to_string())?;
    let workflow = &state.workflows[&native_workflow_id().to_string()];
    let prior = &world.baseline["durable"];
    let root_id = blocked_task_id().to_string();
    let root = &prior["tasks"][&root_id];
    let review_id = CRITIC_TASK.to_string();
    let base = state
        .main_head
        .as_deref()
        .unwrap_or_else(|| root["base_revision"].as_str().unwrap());
    let action = state
        .actions
        .values()
        .find(|row| row["source_key"] == format!("{CONTINUATION_PREFIX}{FIRST_KEY}"))
        .ok_or_else(|| "the durable continuation action was not stored".to_string())?;
    let events = state.task_events(blocked_task_id());
    let fresh_events = state.task_events(Uuid::parse_str(id).unwrap());
    ensure(
        receipt["policy"] == CONTINUATION_POLICY && receipt["status"] == "plan_queued"
            && receipt["source_sha256"] == world.inspected.as_ref().unwrap()["source_sha256"]
            && receipt["retained_sources"] == world.inspected.as_ref().unwrap()["retained_sources"]
            && receipt["prior_state"]["phase"] == "escalated"
            && receipt["prior_state"]["escalation_reason"] == INCIDENT
            && receipt["preserved_retry_events"] == json!([state.retry_events[&HISTORICAL_VERDICT.to_string()]])
            && receipt["repair_budget_sha256"] == sha256_canonical(&prior["budgets"][&root_id])
            && receipt["base_revision"] == base && task["base_revision"] == base
            && task["mode"] == "plan" && task["status"] == "queued" && task["revision"] == 1
            && task["agent_profile"] == PROFILE && task["workflow_required"] == true
            && task["review_required"] == true && task["parent_task_id"] == root_id
            && task["repair_root_task_id"] == root_id
            && task["acceptance_criteria"] == root["acceptance_criteria"]
            && task["prompt"].as_str().is_some_and(|text| text.contains(INCIDENT_NOTE)
                && text.contains("Earlier approvals do not approve this new Plan."))
            && task["recipe_digest"] == workflow["snapshot"]["recipes"]["author_plan"]["digest"]
            && workflow["enabled"] == true && workflow["phase"] == "plan"
            && workflow["plan_revisions"] == receipt["prior_state"]["plan_revisions"]
            && action["finish_receipt"]["receipt"] == *receipt && action["status"] == "completed"
            && state.tasks.len() == prior["tasks"].as_object().unwrap().len()+1
            && state.tasks[&root_id] == *root && state.tasks[&review_id] == prior["tasks"][&review_id]
            && json!(state.attempts) == prior["attempts"] && json!(state.reviews) == prior["reviews"]
            && json!(state.receipts) == prior["receipts"] && json!(state.budgets) == prior["budgets"]
            && json!(state.plan_decisions) == world.baseline["plan_decisions"]
            && json!(state.retry_events) == world.baseline["retry_events"]
            && state.job_notifications == 1
            && events[events.len()-2]["payload"]["stage"] == "policy_incident_continued"
            && events.last().unwrap()["payload"]["related_task_id"] == id
            && fresh_events.len() == 1 && fresh_events[0]["payload"]["stage"] == "fresh_plan_required",
        "continuation must queue one new reviewed Plan while retaining the original tasks and budgets",
    )
}

#[test]
fn native_policy_incident_continuation_contract() {
    let steps = Steps::<Continuation>::new()
        .given(
            "the operator can continue a stopped workflow after its role grant changed",
            |world, _| {
                world.db = Some(incident_rows());
                world.branch = BRANCH.into();
                world.project = PROJECT.into();
                world.key = FIRST_KEY;
                world.note = INCIDENT_NOTE.into();
                world.capture();
                Ok(())
            },
        )
        .when("the retained workflow is inspected twice", |world, _| {
            let first = world.inspect().map_err(|error| error.to_string())?;
            let repeat = world.inspect().map_err(|error| error.to_string())?;
            ensure(
                first == repeat,
                "inspection must report a stable fingerprint",
            )?;
            world.inspected = Some(first);
            Ok(())
        })
        .when(
            "the operator submits the inspected continuation with {}",
            |world, args| {
                let detail = args[0].as_str();
                let stale = matches!(detail, "new source history" | "new retry evidence");
                if stale {
                    world.inspected = Some(world.inspect().map_err(|error| error.to_string())?);
                }
                {
                    let mut db = lock_db(world.db());
                    let root_id = blocked_task_id().to_string();
                    let workflow_id = native_workflow_id().to_string();
                    match detail {
                        "the recorded main head" | "an unowned branch" | "a full project queue" => {
                        }
                        "no recorded main head" => db.main_head = None,
                        "new source history" => {
                            db.tasks.get_mut(&root_id).unwrap()["revision"] = json!(8)
                        }
                        "new retry evidence" => {
                            db.retry_events
                                .get_mut(&HISTORICAL_VERDICT.to_string())
                                .unwrap()["used"] = json!(3)
                        }
                        "an unrelated escalation" => {
                            db.workflows.get_mut(&workflow_id).unwrap()["escalation_reason"] =
                                json!("a different handoff")
                        }
                        "no ready reviewer" => {
                            db.readiness[0]["profiles"].as_array_mut().unwrap().pop();
                        }
                        "an operator cancellation receipt" => {
                            db.control_receipts.insert("cancelled-by-owner".into(), json!({
                            "task_id": root_id, "project_alias": PROJECT, "action": "cancel",
                            "idempotency_key": "cancelled-by-owner",
                        }));
                        }
                        "an operator cancellation event" => {
                            record_event(
                                &mut db,
                                PROJECT,
                                blocked_task_id(),
                                "cancel_requested",
                                json!({}),
                                &Actor::new(ActorKind::Operator, "owner"),
                                Some("operator_request"),
                                None,
                                false,
                            );
                        }
                        "a running retained task" => {
                            db.tasks.get_mut(&root_id).unwrap()["status"] = json!("running")
                        }
                        "a leased retained attempt" => {
                            db.attempts.get_mut(&AUTHOR_ATTEMPT.to_string()).unwrap()
                                ["lease_expires_at"] = json!("2026-11-27T03:00:00Z")
                        }
                        "a missing stop receipt" => {
                            db.receipts.remove(&STOP_RECEIPT.to_string());
                        }
                        "a retained publication" => {
                            db.publications.insert(
                                "closed-publication".into(),
                                json!({"task_id": root_id, "status": "completed"}),
                            );
                        }
                        "an open retry event" => {
                            db.retry_events
                                .get_mut(&HISTORICAL_VERDICT.to_string())
                                .unwrap()["status"] = json!("open")
                        }
                        "a fully consumed historical event" => {
                            db.retry_events
                                .get_mut(&HISTORICAL_VERDICT.to_string())
                                .unwrap()["used"] = json!(20)
                        }
                        "a spent plan allowance" => {
                            let workflow = db.workflows.get_mut(&workflow_id).unwrap();
                            workflow["plan_revisions"] =
                                workflow["snapshot"]["max_plan_revisions"].clone();
                        }
                        other => return Err(format!("unexpected incident scenario: {other}")),
                    }
                    if detail == "a full project queue" {
                        for index in 1..=8 {
                            let id = Uuid::from_u128(1050 + index).to_string();
                            db.tasks.insert(
                                id.clone(),
                                json!({"id": id, "project_alias": PROJECT, "status": "queued"}),
                            );
                        }
                    }
                }
                if detail == "an unowned branch" {
                    world.branch = "feature/unowned".into();
                }
                if !stale {
                    world.inspected = Some(world.inspect().map_err(|error| error.to_string())?);
                }
                world.capture();
                world.execute();
                Ok(())
            },
        )
        .when(
            "an admitted continuation is sent again with {}",
            |world, args| {
                world.inspected = Some(world.inspect().map_err(|error| error.to_string())?);
                world.execute();
                world.first = Some(world.receipt()?.clone());
                match args[0].as_str() {
                    "the original request" => {}
                    "a different note" => world.note = "Different authorization.".into(),
                    "a new key for the same incident" => {
                        world.key = SECOND_KEY;
                        let mut db = lock_db(world.db());
                        let workflow = db
                            .workflows
                            .get_mut(&native_workflow_id().to_string())
                            .unwrap();
                        workflow["enabled"] = json!(false);
                        workflow["phase"] = json!("escalated");
                        workflow["escalation_reason"] = json!(INCIDENT);
                    }
                    other => return Err(format!("unexpected continuation replay: {other}")),
                }
                world.capture();
                world.execute();
                Ok(())
            },
        )
        .then(
            "inspection identifies the retained tasks without writing state",
            |world, _| {
                let document = world.inspected.as_ref().unwrap();
                let bindings = document["retained_sources"].as_array().unwrap();
                ensure(
                    document["policy"] == CONTINUATION_POLICY
                        && document["source_sha256"]
                            .as_str()
                            .is_some_and(|text| text.len() == 64)
                        && bindings.len() == 2
                        && bindings.iter().any(|row| {
                            row["id"] == blocked_task_id().to_string()
                                && row["revision"] == "7"
                                && row["latest_attempt_id"] == AUTHOR_ATTEMPT.to_string()
                        })
                        && world.snapshot() == world.baseline,
                    "inspection must bind the exact stopped source with no effects",
                )
            },
        )
        .then(
            "a new Plan queues with the original history and allowance intact",
            |world, _| queued(world),
        )
        .then(
            "the original Plan receipt returns without additional effects",
            |world, _| {
                ensure(
                    Some(world.receipt()?) == world.first.as_ref()
                        && world.snapshot() == world.baseline,
                    "an exact replay cannot queue a second Plan or consume more allowance",
                )
            },
        )
        .then(
            "continuation is rejected with status {} and code {} without effects",
            |world, args| {
                let status = args[0].parse().map_err(|_| "invalid status".to_string())?;
                ensure(
                    world.result.as_ref() == Some(&Err(WorkError::rejected(status, &args[1]))),
                    format!("expected {status} {}, got {:?}", args[1], world.result),
                )?;
                ensure(
                    world.snapshot() == world.baseline,
                    "the refused continuation cannot change its stored workflow or queue",
                )
            },
        );
    let report = verify(
        include_str!("../../features/saga_policy_incident.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 21);
}

#[path = "unstarted_plan.rs"]
mod unstarted_plan;
