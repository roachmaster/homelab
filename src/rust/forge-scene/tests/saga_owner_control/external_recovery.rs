use super::*;
use forge_work::canonical::canonical_json;
use forge_work::external_overrides::REVIEWER_EXHAUSTION_REASON;
use forge_work::operator_dtos::ExternalInfrastructureRetry;
use saga_harness::lock_db;
use std::sync::Mutex;

const FIRST: Uuid = Uuid::from_u128(1101);
const SECOND: Uuid = Uuid::from_u128(1102);
const CODE_SOURCE: Uuid = Uuid::from_u128(1103);
const CODE_REVIEW: Uuid = Uuid::from_u128(1104);
const CODE_ASSIGNMENT: Uuid = Uuid::from_u128(1105);
const PREPARE: Uuid = Uuid::from_u128(1106);
const EVENT: Uuid = Uuid::from_u128(1107);
const FIX: &str = "9182918291829182918291829182918291829182";
const CODE: &str = "The externally published implementation and its isolated candidate.";

#[derive(Clone, Copy, Default, PartialEq)]
enum Source {
    #[default]
    Plan,
    Transport,
    Code,
}

impl Source {
    fn review(self) -> Uuid {
        if self == Self::Code {
            CODE_REVIEW
        } else {
            review_id()
        }
    }

    fn task(self) -> Uuid {
        if self == Self::Code {
            CODE_SOURCE
        } else {
            root_task_id()
        }
    }

    fn failure(self) -> &'static str {
        if self == Self::Code {
            "needs_reconcile"
        } else {
            "failed"
        }
    }

    fn phase(self) -> &'static str {
        if self == Self::Code {
            "implement"
        } else {
            "plan"
        }
    }

    fn summary(self) -> &'static str {
        match self {
            Self::Plan => "The immutable execution context is unavailable.",
            Self::Transport => "The coding agent returned malformed machine output.",
            Self::Code => "The complete external review context is unavailable.",
        }
    }
}

fn external_rows(source: Source) -> SharedDb {
    let db = shared_db();
    World {
        db: Some(db.clone()),
        ..World::default()
    }
    .seed_exhausted();
    let mut state = lock_db(&db);
    let workflow = state
        .workflows
        .get_mut(&ext_workflow_id().to_string())
        .unwrap();
    workflow["state"]["review_retries"] = json!(if source == Source::Plan { 1 } else { 20 });
    workflow["state"]["operator_infrastructure_rescues"] = json!([]);
    workflow["state"]["escalation_reason"] = json!(if source == Source::Plan {
        "The external review context was unavailable."
    } else {
        REVIEWER_EXHAUSTION_REASON
    });
    let candidate = json!({
        "candidate_commit": "c".repeat(40), "candidate_tree": "d".repeat(40),
        "integration_base": "b".repeat(40), "prepare_action_id": PREPARE.to_string(),
    });
    let plan_sha = sha256_hex(PLAN_CONTENT.as_bytes());
    let code_sha = sha256_hex(CODE.as_bytes());
    let plan_receipt = json!({"review_id": review_id().to_string(), "decision": "approve"});
    let approved_plan = json!({
        "assignment_id": plan_assignment_id().to_string(), "sha256": plan_sha, "content": PLAN_CONTENT,
    });
    if source == Source::Code {
        workflow["active_task_id"] = json!(CODE_SOURCE.to_string());
        workflow["state"]["active_review_id"] = json!(CODE_REVIEW.to_string());
        workflow["state"]["plan_review"] = plan_receipt.clone();
        workflow["state"]["approved_plan"] = approved_plan.clone();
        workflow["state"]["candidate"] = candidate.clone();
        workflow["state"]["candidate_source"] =
            json!({"source_assignment_id": CODE_ASSIGNMENT.to_string(), "source_sha256": code_sha});
    }
    let critic = state.tasks.get_mut(&critic_task_id().to_string()).unwrap();
    critic["status"] = json!(source.failure());
    critic["base_revision"] = if source == Source::Code {
        candidate["candidate_commit"].clone()
    } else {
        json!("b".repeat(40))
    };
    let attempt = state
        .attempts
        .get_mut(&critic_attempt_id().to_string())
        .unwrap();
    attempt["owner_id"] = json!(OWNER);
    attempt["project_alias"] = json!(PROJECT);
    attempt["phase"] = json!("stopped");
    attempt["reservation_active"] = json!(false);
    attempt["published_at"] = json!("2026-11-27T01:00:00+00:00");
    attempt["outcome"] = json!(source.failure());
    attempt["summary"] = json!(source.summary());
    for field in [
        "result_sha256",
        "result_byte_count",
        "result_chunk_count",
        "chunks",
    ] {
        attempt[field] = Value::Null;
    }
    let stopped = state.receipts.get_mut(&receipt_id().to_string()).unwrap();
    stopped["receipt_id"] = json!(receipt_id().to_string());
    stopped["owner_id"] = json!(OWNER);
    stopped["project_alias"] = json!(PROJECT);
    stopped["task_revision"] = json!(5);
    stopped["created_at"] = json!("2026-11-27T01:07:00+00:00");
    let plan_review = state.reviews.get_mut(&review_id().to_string()).unwrap();
    let mut review = plan_review.clone();
    let mut target: Value =
        serde_json::from_str(plan_review["target_json"].as_str().unwrap()).unwrap();
    if source == Source::Code {
        plan_review["status"] = json!("approved");
        plan_review["receipt"] = plan_receipt;
        plan_review["verdict"]["decision"] = json!("approve");
        plan_review["verdict"]["findings"] = json!([]);
        target["review_id"] = json!(CODE_REVIEW.to_string());
        target["target_kind"] = json!("code");
        target["source_task_id"] = json!(CODE_SOURCE.to_string());
        target["source_assignment_id"] = json!(CODE_ASSIGNMENT.to_string());
        target["source_sha256"] = json!(code_sha);
        target["source_content"] = json!(CODE);
        target["review_base_revision"] = candidate["candidate_commit"].clone();
        target["approved_plan"] = approved_plan;
        target["candidate"] = candidate.clone();
        review["source_assignment_id"] = json!(CODE_ASSIGNMENT.to_string());
        review["source_sha256"] = json!(code_sha);
        review["target_kind"] = json!("code");
        state.tasks.insert(CODE_SOURCE.to_string(), json!({
            "id": CODE_SOURCE.to_string(), "project_alias": PROJECT, "owner_id": OWNER,
            "workflow_id": ext_workflow_id().to_string(), "mode": "implement", "status": "cancelled",
            "revision": 3, "base_revision": "b".repeat(40), "agent_profile": AUTHOR,
            "recipe_digest": "author-implement", "cancelled_at": "2026-11-27T01:30:00+00:00",
        }));
        state.workflow_tasks.push(json!({
            "task_id": CODE_SOURCE.to_string(), "workflow_id": ext_workflow_id().to_string(),
            "project_alias": PROJECT, "role": "implementation",
        }));
        state.ext_artifacts.insert(
            CODE_SOURCE.to_string(),
            json!({
                "assignment_id": CODE_ASSIGNMENT.to_string(), "sha256": code_sha, "content": CODE,
            }),
        );
        state.actions.insert(PREPARE.to_string(), json!({
            "action_id": PREPARE.to_string(), "workflow_id": ext_workflow_id().to_string(),
            "kind": "prepare", "status": "completed", "result": {"receipt": candidate},
            "intent": {"source_task_id": CODE_SOURCE.to_string(), "source_assignment_id": CODE_ASSIGNMENT.to_string(),
                "source_sha256": code_sha},
        }));
    }
    let target_json = canonical_json(&target);
    let target_sha = sha256_hex(target_json.as_bytes());
    review["id"] = json!(source.review().to_string());
    review["review_id"] = json!(source.review().to_string());
    review["source_task_id"] = json!(source.task().to_string());
    review["status"] = json!("reviewing");
    review["target_json"] = json!(target_json);
    review["target_sha256"] = json!(target_sha);
    for field in [
        "reviewer_attempt_id",
        "reviewer_result_sha256",
        "verdict",
        "receipt",
    ] {
        review[field] = Value::Null;
    }
    state.reviews.insert(source.review().to_string(), review);
    if source != Source::Plan {
        state.retry_events.insert(
            EVENT.to_string(),
            json!({
                "event_id": EVENT.to_string(), "kind": "reviewer_correction", "status": "exhausted",
                "used": 20, "limit": 20, "workflow_id": ext_workflow_id().to_string(),
                "review_id": source.review().to_string(), "task_id": critic_task_id().to_string(),
                "attempt_id": critic_attempt_id().to_string(), "target_sha256": target_sha,
                "failure_status": source.failure(),
            }),
        );
    }
    drop(state);
    db
}

#[derive(Default)]
struct ProofCalls {
    grants: usize,
    locks: Vec<(Uuid, Uuid)>,
    exhausted: usize,
}

struct Grant {
    db: SharedDb,
    calls: Arc<Mutex<ProofCalls>>,
    deny: bool,
}

impl ExternalGrantProvider for Grant {
    fn acquire(
        &self,
        owner: &str,
        project: &str,
        reviewer: &str,
        workflow: Uuid,
    ) -> Result<Box<dyn EvidenceLock>, WorkError> {
        self.calls.lock().unwrap().grants += 1;
        if self.deny
            || (owner, project, reviewer, workflow) != (OWNER, PROJECT, REVIEWER, ext_workflow_id())
        {
            return Err(WorkError::rejected(403, "denied"));
        }
        Ok(Box::new(Evidence {
            db: self.db.clone(),
            calls: self.calls.clone(),
        }))
    }
}

struct Evidence {
    db: SharedDb,
    calls: Arc<Mutex<ProofCalls>>,
}

impl EvidenceLock for Evidence {
    fn lock_review_evidence(&mut self, review: Uuid, attempt: Uuid) -> Result<(), WorkError> {
        let state = lock_db(&self.db);
        if !state.reviews.contains_key(&review.to_string())
            || !state.attempts.contains_key(&attempt.to_string())
        {
            return Err(WorkError::rejected(409, "reconcile_required"));
        }
        self.calls.lock().unwrap().locks.push((review, attempt));
        Ok(())
    }

    fn exhausted_reviewer_event(
        &mut self,
        review: Uuid,
        task: Uuid,
        attempt: Uuid,
        hash: &str,
        status: &str,
    ) -> Result<Option<Value>, WorkError> {
        self.calls.lock().unwrap().exhausted += 1;
        Ok(lock_db(&self.db)
            .retry_events
            .values()
            .find(|event| {
                event["review_id"] == review.to_string()
                    && event["task_id"] == task.to_string()
                    && event["attempt_id"] == attempt.to_string()
                    && event["target_sha256"] == hash
                    && event["failure_status"] == status
            })
            .cloned())
    }

    fn exhausted_planning_event(&mut self, _: Uuid, _: &str) -> Result<Option<Value>, WorkError> {
        Err(WorkError::store("unexpected planning evidence request"))
    }

    fn has_planning_retry_event(&mut self) -> Result<bool, WorkError> {
        Err(WorkError::store("unexpected planning retry probe"))
    }
}

#[derive(Default)]
struct Recovery {
    db: Option<SharedDb>,
    baseline: Value,
    source: Source,
    calls: Arc<Mutex<ProofCalls>>,
    command: Option<ExternalInfrastructureRetry>,
    grants: bool,
    deny_grant: bool,
    retry_events: bool,
    result: Option<Result<Value, WorkError>>,
    prior: Option<Value>,
}

impl Recovery {
    fn start(&mut self, source: Source) {
        self.db = Some(external_rows(source));
        self.source = source;
        self.retry_events = source != Source::Plan;
        self.grants = true;
        self.command = Some(
            ExternalInfrastructureRetry::new(
                PROJECT,
                ext_workflow_id(),
                root_task_id(),
                7,
                3,
                FIRST,
                "Restore the external reviewer context after the deployed fix.",
                FIX,
            )
            .unwrap(),
        );
        self.capture();
    }

    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }

    fn snapshot(&self) -> Value {
        let state = lock_db(self.db());
        json!({
            "workflows": state.workflows, "tasks": state.tasks, "reviews": state.reviews,
            "attempts": state.attempts, "receipts": state.receipts, "retry_events": state.retry_events,
            "artifacts": state.ext_artifacts, "assignments": state.assignments, "actions": state.actions,
            "controls": state.control_receipts, "events": state.events, "notifications": state.job_notifications,
        })
    }

    fn capture(&mut self) {
        self.baseline = self.snapshot()
    }

    fn recover(&mut self) {
        let grants = self.grants.then(|| {
            Arc::new(Grant {
                db: self.db().clone(),
                calls: self.calls.clone(),
                deny: self.deny_grant,
            }) as Arc<dyn ExternalGrantProvider>
        });
        let store = external_store_with_grants(self.db(), self.retry_events, grants);
        self.result = Some(store.recover_review_infrastructure(self.command.as_ref().unwrap()));
    }

    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(receipt)) => Ok(receipt),
            other => Err(format!(
                "expected a fresh-source recovery receipt, got {other:?}"
            )),
        }
    }
}

fn restored(world: &Recovery) -> Result<(), String> {
    let receipt = world.receipt()?;
    let state = lock_db(world.db());
    let workflow = &state.workflows[&ext_workflow_id().to_string()];
    let root = &state.tasks[&root_task_id().to_string()];
    let prior = &world.baseline["workflows"][ext_workflow_id().to_string()];
    let source = &state.tasks[&world.source.task().to_string()];
    let restored_state = &workflow["state"];
    let rescue = &restored_state["operator_infrastructure_rescues"][0];
    let original_review = &world.baseline["reviews"][world.source.review().to_string()];
    let mut expected_review = original_review.clone();
    expected_review["status"] = json!("escalated");
    let event = state
        .events
        .last()
        .ok_or_else(|| "missing fresh-source checkpoint".to_string())?;
    ensure(
        receipt["workflow_revision"] == 8 && receipt["root_revision"] == 4
            && receipt["phase"] == world.source.phase() && receipt["trusted_source_pending"] == true
            && receipt["deployed_fix_revision"] == FIX
            && workflow["revision"] == 8 && workflow["enabled"] == true && workflow["phase"] == world.source.phase()
            && workflow["active_task_id"] == world.source.task().to_string()
            && restored_state["operator_rescue_pending"] == true && restored_state["base_revision"].is_null()
            && restored_state["operator_source_epoch"] == receipt["operator_rescue_id"]
            && restored_state["review_retries"] == prior["state"]["review_retries"]
            && workflow["plan_revisions"] == prior["plan_revisions"] && workflow["code_revisions"] == prior["code_revisions"]
            && root["status"] == "awaiting_review" && root["revision"] == 4 && root["cancelled_at"].is_null()
            && source["status"] == "awaiting_review" && source["revision"] == 4 && source["latest_attempt_id"].is_null()
            && rescue["receipt"] == *receipt && rescue["prior_review_id"] == world.source.review().to_string()
            && rescue["prior_attempt_id"] == critic_attempt_id().to_string()
            && rescue["prior_reconciliation_receipt_id"] == receipt_id().to_string()
            && rescue["source_sha256"] == original_review["source_sha256"]
            && state.reviews[&world.source.review().to_string()] == expected_review
            && state.job_notifications == 1 && event["kind"] == "checkpoint"
            && event["payload"]["related_task_id"] == world.source.task().to_string(),
        "external recovery must record one fresh-source request while preserving the original budget and review",
    )?;
    ensure(
        json!(state.ext_artifacts) == world.baseline["artifacts"]
            && json!(state.attempts) == world.baseline["attempts"]
            && json!(state.receipts) == world.baseline["receipts"]
            && json!(state.retry_events) == world.baseline["retry_events"]
            && json!(state.actions) == world.baseline["actions"]
            && json!(state.assignments) == world.baseline["assignments"],
        "recovery may not change frozen external artifacts, attempts, admissions or prepared work",
    )?;
    let calls = world.calls.lock().unwrap();
    ensure(
        calls.locks == [(world.source.review(), critic_attempt_id())],
        "expected the exact stopped reviewer evidence lock",
    )?;
    if world.source == Source::Plan {
        ensure(
            receipt["operator_exception"].is_null() && calls.exhausted == 0,
            "ordinary context recovery needs no transport exception",
        )
    } else {
        let kind = if world.source == Source::Code {
            "post_fix_code_context_review"
        } else {
            "post_fix_transport_review"
        };
        ensure(
            receipt["operator_exception"]["kind"] == kind
                && receipt["operator_exception"]["automatic_retry_admissions"] == 0
                && receipt["operator_exception"]["retained_retry_event"]
                    == world.baseline["retry_events"][EVENT.to_string()]
                && calls.exhausted == 1
                && restored_state["approved_plan"] == prior["state"]["approved_plan"]
                && restored_state["candidate"] == prior["state"]["candidate"],
            "post-fix rescue must retain the spent event and prior approved content",
        )
    }
}

#[test]
fn external_infrastructure_recovery_contract() {
    let steps = Steps::<Recovery>::new()
        .given("the operator can recover an external Plan with unavailable context", |world, _| {
            world.start(Source::Plan);
            Ok(())
        })
        .given("the operator can recover external Plan transport after the retry limit", |world, _| {
            world.start(Source::Transport);
            Ok(())
        })
        .given("the operator can recover an external code review with its historical Plan and candidate", |world, _| {
            world.start(Source::Code);
            Ok(())
        })
        .when("the operator submits the authorized infrastructure recovery", |world, _| {
            world.recover();
            Ok(())
        })
        .when("the recorded recovery is submitted again with {}", |world, args| {
            world.recover();
            world.prior = Some(world.receipt()?.clone());
            match args[0].as_str() {
                "the original fields" => {}
                "a different reason" => world.command.as_mut().unwrap().reason = "A different signed operator intent.".into(),
                "a different key" => world.command.as_mut().unwrap().idempotency_key = SECOND,
                other => return Err(format!("unexpected replay variant: {other}")),
            }
            world.capture();
            world.recover();
            Ok(())
        })
        .when("the operator requests recovery with {}", |world, args| {
            {
                let mut db = lock_db(world.db());
                match args[0].as_str() {
                    "no configured grant provider" | "a denied grant" | "a stale revision" | "no retry event support" => {}
                    "a disabled author scope" => db.scope_disabled.push(AUTHOR.into()),
                    "a held workflow lease" => db.workflows.get_mut(&ext_workflow_id().to_string())
                        .unwrap()["lease_token"] = json!("active-workflow-lease"),
                    "no failed native reviewer receipt" => { db.receipts.remove(&receipt_id().to_string()); }
                    "a changed stop unit" => db.receipts.get_mut(&receipt_id().to_string())
                        .unwrap()["stop_proof"]["unit_name"] = json!("another.service"),
                    "a missing exhaustion event" => { db.retry_events.remove(&EVENT.to_string()); }
                    "an exhaustion event for a different target" => db.retry_events.get_mut(&EVENT.to_string())
                        .unwrap()["target_sha256"] = json!("a".repeat(64)),
                    "an explicit cancellation" => {
                        db.control_receipts.insert("cancel".into(), json!({"task_id": root_task_id().to_string(), "action": "cancel"}));
                    }
                    "another workflow action" => {
                        db.actions.insert("pending".into(), json!({"workflow_id": ext_workflow_id().to_string(), "status": "pending"}));
                    }
                    "changed author artifact bytes" => db.ext_artifacts.get_mut(&world.source.task().to_string())
                        .unwrap()["content"] = json!("These bytes differ from the admitted review target."),
                    "a changed approved-Plan verdict" => {
                        let row = db.reviews.get_mut(&review_id().to_string()).unwrap();
                        row["verdict"]["decision"] = json!("revise");
                        row["verdict"]["findings"] = json!([{
                            "finding_id": "F-1", "category": "scope",
                            "summary": "The Plan needs another decision.", "status": "open",
                        }]);
                    }
                    "a stale prepared candidate" => db.actions.get_mut(&PREPARE.to_string())
                        .unwrap()["result"]["receipt"]["candidate_commit"] = json!(FIX),
                    "a failure to record the restored workflow" => db.external_save_failure = true,
                    other => return Err(format!("unexpected external evidence variation: {other}")),
                }
            }
            match args[0].as_str() {
                "no configured grant provider" => world.grants = false,
                "a denied grant" => world.deny_grant = true,
                "a stale revision" => world.command.as_mut().unwrap().expected_root_revision = 2,
                "no retry event support" => world.retry_events = false,
                _ => {}
            }
            world.capture();
            world.recover();
            Ok(())
        })
        .then("the original source returns to its workflow with the spent allowance retained", |world, _| restored(world))
        .then("the original receipt returns without repeating the evidence lock", |world, _| {
            let calls = world.calls.lock().unwrap();
            ensure(Some(world.receipt()?) == world.prior.as_ref() && world.snapshot() == world.baseline
                && calls.grants == 2 && calls.locks.len() == 1,
                "replay must reauthorize the grant while preserving the original spent admission")
        })
        .then("the infrastructure recovery is rejected with status {} and code {} without effects", |world, args| {
            let status = args[0].parse().map_err(|_| "invalid status".to_string())?;
            ensure(world.result.as_ref() == Some(&Err(WorkError::rejected(status, &args[1]))),
                format!("expected {status} {}, got {:?}", args[1], world.result))?;
            ensure(world.snapshot() == world.baseline, "rejected recovery must have no persistent effects")
        })
        .then("the workflow write failure rolls back the source and review changes", |world, _| {
            ensure(world.result.as_ref() == Some(&Err(WorkError::store("workflow fixture write failed"))),
                format!("expected the fixture write error, got {:?}", world.result))?;
            ensure(world.snapshot() == world.baseline, "transaction rollback must restore source and reviewed artifacts")
        });
    let report = verify(
        include_str!("../../features/saga_external_recovery.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 22);
}
