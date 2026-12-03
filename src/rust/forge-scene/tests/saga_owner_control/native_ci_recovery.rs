use super::*;
use forge_work::native_ci_postfix::{
    NativeCiPostfix, NativeCiPostfixRecovery, NativeCiReprepare, NativeCiReprepareRecovery,
    NativePostfixEvidence, PostfixEventLock, PostfixLedgerPort, PostfixProofPort,
    ReprepareProofPort, POSTFIX_POLICY, POSTFIX_REASON, REPREPARE_POLICY, REPREPARE_REASON,
};
use forge_work::owner_reverification::SOURCE as SOURCE_COLUMNS;
use std::cell::RefCell;

const INFRA_EVENT: Uuid = Uuid::from_u128(997);
const FIX: &str = "8888888888888888888888888888888888888888";
const HELPER: &str = "8686868686868686868686868686868686868686868686868686868686868686";
const EVENT_DIGEST: &str = "9797979797979797979797979797979797979797979797979797979797979797";

fn review_rows(postfix: bool) -> SharedDb {
    let db = seed();
    let mut state = lock_db(&db);
    state.workflow_tx_owner = Some("owner".into());
    let reason = if postfix {
        POSTFIX_REASON
    } else {
        REPREPARE_REASON
    };
    state
        .workflows
        .get_mut(&native_workflow_id().to_string())
        .unwrap()["escalation_reason"] = json!(reason);
    let review = state.reviews.get_mut(&REVIEW.to_string()).unwrap();
    let head = review["candidate_commit"].clone();
    let checks = if postfix {
        (1..=45).map(|index| json!({
            "check_id": format!("required-check-{index}"), "status": "not_run", "head_sha": head,
        })).collect()
    } else {
        Vec::new()
    };
    let verification = json!({
        "checks_passed": false, "cleanup_confirmed": true, "checks": checks,
        "failure_stage": "checks", "exception_type": "PublicationError",
    });
    review["status"] = json!("handoff");
    review["phase"] = json!("local");
    review["reason"] = json!(reason);
    review["finish_token"] = json!("historical-verification-finish");
    review["infrastructure_retries"] = json!(if postfix { 20 } else { 0 });
    review["reconciliation_receipt_id"] = json!(STOP_RECEIPT.to_string());
    review["verification"] = verification.clone();
    review["finish_receipt"] = json!({
        "status": "handoff", "review_id": REVIEW.to_string(),
        "outcome": {
            "disposition": "handoff", "reason": reason, "verification": verification,
            "candidate_commit": head, "gate_manifest_sha256": review["gate_manifest_sha256"],
        },
    });
    let attempt = state.attempts.get_mut(&AUTHOR_ATTEMPT.to_string()).unwrap();
    attempt["workflow_id"] = json!(native_workflow_id().to_string());
    attempt["plan_decision_id"] = json!(PLAN.to_string());
    state.attempts.get_mut(&CRITIC_ATTEMPT.to_string()).unwrap()["phase"] = json!("stopped");
    state.plan_decisions.get_mut(&PLAN.to_string()).unwrap()["task_id"] =
        json!(blocked_task_id().to_string());
    state.attempts.get_mut(&PLAN_ATTEMPT.to_string()).unwrap()["task_id"] =
        json!(blocked_task_id().to_string());
    state.attempts.get_mut(&PLAN_ATTEMPT.to_string()).unwrap()["phase"] = json!("stopped");
    if postfix {
        state.retry_events.insert(
            INFRA_EVENT.to_string(),
            json!({
                "event_id": INFRA_EVENT.to_string(), "scope_id": native_workflow_id().to_string(),
                "owner_id": "owner", "project_alias": PROJECT, "scope_kind": "native_workflow",
                "kind": "infrastructure", "status": "exhausted", "used": 20, "limit": 20,
                "digest": EVENT_DIGEST,
            }),
        );
    }
    drop(state);
    db
}

#[derive(Default)]
struct Effects {
    proof_calls: usize,
    ledger_keys: Vec<(String, String, Uuid, Uuid, Uuid)>,
    reviews_at_release: Vec<usize>,
}

type Observed = Rc<RefCell<Effects>>;

struct Proof {
    observed: Observed,
    mismatch: bool,
}

impl PostfixProofPort for Proof {
    fn acquire(
        &self,
        command: &NativeCiPostfix,
        _task: &Value,
        review: &Value,
        _workflow: &Value,
    ) -> Result<NativePostfixEvidence, WorkError> {
        self.observed.borrow_mut().proof_calls += 1;
        let digest = if self.mismatch {
            "a".repeat(64)
        } else {
            EVENT_DIGEST.into()
        };
        NativePostfixEvidence::new(
            REVIEW,
            review["candidate_commit"].as_str().unwrap().into(),
            digest,
            command.deployed_fix_revision.clone(),
            command.new_helper_sha256.clone(),
            json!({"cleanup_confirmed": true, "checks_executed": 0, "matched_m38_policy": true}),
        )
        .map_err(WorkError::store)
    }
}

impl ReprepareProofPort for Proof {
    fn acquire(
        &self,
        _task: &Value,
        _review: &Value,
        _workflow: &Value,
    ) -> Result<Value, WorkError> {
        self.observed.borrow_mut().proof_calls += 1;
        Ok(json!({"process_started": self.mismatch, "observation": "checkout context changed"}))
    }
}

struct Ledger {
    db: SharedDb,
    observed: Observed,
}

impl PostfixLedgerPort for Ledger {
    fn acquire(
        &self,
        owner: &str,
        project: &str,
        workflow: Uuid,
        review: Uuid,
        event: Uuid,
    ) -> Result<Box<dyn PostfixEventLock>, WorkError> {
        self.observed.borrow_mut().ledger_keys.push((
            owner.into(),
            project.into(),
            workflow,
            review,
            event,
        ));
        Ok(Box::new(EventLock(Ledger {
            db: self.db.clone(),
            observed: self.observed.clone(),
        })))
    }
}

struct EventLock(Ledger);

impl PostfixEventLock for EventLock {
    fn event_id(&self) -> Uuid {
        INFRA_EVENT
    }
    fn source_digest(&self) -> &str {
        EVENT_DIGEST
    }
}

impl Drop for EventLock {
    fn drop(&mut self) {
        let count = lock_db(&self.0.db).reviews.len();
        self.0.observed.borrow_mut().reviews_at_release.push(count);
    }
}

fn recovery_store(db: SharedDb, retry_events: bool) -> WorkflowStore {
    let profiles: Vec<_> = ["agy-author", "codex-reviewer"]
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
    let config = CoordinatorConfig {
        owner: "owner".into(),
        allowed_projects: vec![PROJECT.into()],
        allowed_modes: ["plan", "implement", "review"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        max_pending: 8,
        profiles: profiles.clone(),
        project_workflows: vec![(
            PROJECT.into(),
            ProjectWorkflowPolicy::new("agy-author", "codex-reviewer", 3, false).unwrap(),
        )],
        repair_policy: repair_policy(),
        workflow_policy_compatibility: "forge-autonomy-v1".into(),
    };
    WorkflowStore::new(
        config,
        Box::new(ResolvingCatalog { profiles }),
        Box::new(SagaTxFactory { db }),
        Box::new(SagaDecisions),
        Box::new(native_matcher),
        retry_events,
    )
}

#[derive(Default)]
struct Recovery {
    db: Option<SharedDb>,
    observed: Observed,
    baseline: Value,
    result: Option<Result<Value, WorkError>>,
    first: Option<Value>,
    postfix: bool,
    revision: i64,
    note: String,
    mismatch: bool,
    retry_events: bool,
}

impl Recovery {
    fn start(&mut self, postfix: bool) {
        self.db = Some(review_rows(postfix));
        self.postfix = postfix;
        self.revision = 7;
        self.retry_events = true;
        self.note = "Verify the stopped source under the corrected CI context.".into();
        self.baseline = self.snapshot()
    }

    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }

    fn snapshot(&self) -> Value {
        let db = lock_db(self.db());
        json!({"persistent": persisted(&db), "retry_events": db.retry_events, "publications": db.publications})
    }

    fn recover(&mut self) {
        let flow = recovery_store(self.db().clone(), self.retry_events);
        let proof = Box::new(Proof {
            observed: self.observed.clone(),
            mismatch: self.mismatch,
        });
        let request_key = "native-ci-stopped-source";
        self.result = Some(if self.postfix {
            let command = NativeCiPostfix::new(
                PROJECT.into(),
                blocked_task_id(),
                self.revision,
                REVIEW,
                STOP_RECEIPT,
                INFRA_EVENT,
                FIX.into(),
                HELPER.into(),
                request_key.into(),
                self.note.clone(),
            )
            .unwrap();
            let ledger = Box::new(Ledger {
                db: self.db().clone(),
                observed: self.observed.clone(),
            });
            NativeCiPostfixRecovery::new(proof, ledger).recover(&flow, &command)
        } else {
            let command = NativeCiReprepare::new(
                PROJECT.into(),
                blocked_task_id(),
                self.revision,
                REVIEW,
                STOP_RECEIPT,
                request_key.into(),
                self.note.clone(),
            )
            .unwrap();
            NativeCiReprepareRecovery::new(proof).recover(&flow, &command)
        })
    }

    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(receipt)) => Ok(receipt),
            other => Err(format!("expected a queued review receipt, got {other:?}")),
        }
    }
}

fn queued(world: &Recovery) -> Result<(), String> {
    let receipt = world.receipt()?;
    let state = lock_db(world.db());
    let old = &state.reviews[&REVIEW.to_string()];
    let new_id = receipt["review_id"].as_str().unwrap();
    let new = state
        .reviews
        .get(new_id)
        .ok_or_else(|| "missing successor review".to_string())?;
    let workflow = &state.workflows[&native_workflow_id().to_string()];
    let task = &state.tasks[&blocked_task_id().to_string()];
    let policy = if world.postfix {
        POSTFIX_POLICY
    } else {
        REPREPARE_POLICY
    };
    let action = state
        .actions
        .values()
        .find(|row| row["intent"]["policy"] == policy)
        .ok_or_else(|| "missing durable recovery action".to_string())?;
    let event = state
        .retry_events
        .get(receipt["infrastructure_event_id"].as_str().unwrap())
        .ok_or_else(|| "missing recovery retry event".to_string())?;
    ensure(
        state.reviews.len() == 2
            && new_id != REVIEW.to_string()
            && old == &world.baseline["persistent"]["reviews"][REVIEW.to_string()]
            && new["status"] == "pending"
            && new["previous_review_id"] == REVIEW.to_string()
            && new["source_revision"] == 8
            && new["review_no"] == 3
            && new["infrastructure_retries"] == if world.postfix { 21 } else { 1 }
            && SOURCE_COLUMNS.iter().all(|key| new[*key] == old[*key])
            && new["candidate_commit"].is_null()
            && new["gate_manifest_sha256"].is_null()
            && new["verification"] == json!({})
            && new["owner_decision"].is_null()
            && workflow["enabled"] == true
            && workflow["phase"] == "checks"
            && task["status"] == "awaiting_review"
            && task["revision"] == 8
            && task["latest_attempt_id"] == AUTHOR_ATTEMPT.to_string()
            && receipt["verification_pending"] == true
            && receipt["approval_granted"] == false
            && action["finish_receipt"]["receipt"] == *receipt
            && state.job_notifications == 2
            && json!(state.attempts) == world.baseline["persistent"]["attempts"]
            && json!(state.budgets) == world.baseline["persistent"]["budgets"],
        "the successor must preserve source and review history while asking only for verification",
    )?;
    let observed = world.observed.borrow();
    ensure(
        observed.proof_calls == 1,
        "recovery must acquire proof exactly once",
    )?;
    if world.postfix {
        ensure(event == &world.baseline["retry_events"][INFRA_EVENT.to_string()]
            && receipt["automatic_attempts_used"] == 20
            && receipt["manual_verification_exception"] == true
            && receipt["automatic_allowance_renewed"] == false
            && observed.ledger_keys == [("owner".into(), PROJECT.into(), native_workflow_id(), REVIEW, INFRA_EVENT)]
            && observed.reviews_at_release == [2],
            "the lock must stay held until the single exception commits, preserving the spent event")
    } else {
        ensure(
            event["status"] == "resolved"
                && event["used"] == 1
                && event["source_id"] == format!("review:{REVIEW}")
                && receipt["infrastructure_status"] == "resolved"
                && receipt["infrastructure_used"] == 1
                && observed.ledger_keys.is_empty(),
            "the infrastructure event must resolve against the newly registered review",
        )
    }
}

#[test]
fn native_ci_recovery_contract() {
    let steps = Steps::<Recovery>::new()
        .given("the operator can reprepare a stopped native CI context", |world, _| {
            world.start(false);
            Ok(())
        })
        .given("the operator can verify a stopped source after the helper fix", |world, _| {
            world.start(true);
            Ok(())
        })
        .when("the operator requests verification of the stopped source", |world, _| {
            world.recover();
            Ok(())
        })
        .when("the operator requests verification with {}", |world, args| {
            {
                let mut db = lock_db(world.db());
                match args[0].as_str() {
                    "a stale revision" | "a process that already started" | "a different proof digest" | "no retry event support" => {}
                    "a changed stop unit" => db.receipts.get_mut(&STOP_RECEIPT.to_string()).unwrap()["stop_proof"]["unit_name"] = json!("wrong.scope"),
                    "an unrelated plan" => db.plan_decisions.get_mut(&PLAN.to_string()).unwrap()["task_id"] = json!(CRITIC_TASK.to_string()),
                    "a mismatched plan artifact" => db.attempts.get_mut(&PLAN_ATTEMPT.to_string()).unwrap()["result_sha256"] = json!(EVENT_DIGEST),
                    "a mismatched finish receipt" => db.reviews.get_mut(&REVIEW.to_string()).unwrap()["finish_receipt"]["outcome"]["candidate_commit"] = json!(FIX),
                    "a checked stage" => {
                        let row = db.reviews.get_mut(&REVIEW.to_string()).unwrap();
                        row["verification"]["checks"][0]["status"] = json!("passed");
                        row["finish_receipt"]["outcome"]["verification"] = row["verification"].clone();
                    }
                    "a pending workflow action" => db.actions.get_mut(&PEER_ACTION.to_string()).unwrap()["status"] = json!("pending"),
                    "a live sibling attempt" => db.attempts.get_mut(&CRITIC_ATTEMPT.to_string()).unwrap()["phase"] = json!("running"),
                    "an operator cancellation" => {
                        db.control_receipts.insert("cancellation".into(), json!({
                            "project_alias": PROJECT, "task_id": blocked_task_id().to_string(), "action": "cancel",
                        }));
                    }
                    "no reviewer readiness" => {
                        db.readiness[0]["profiles"].as_array_mut().unwrap().pop();
                    }
                    "an unspent infrastructure event" => db.retry_events.get_mut(&INFRA_EVENT.to_string()).unwrap()["status"] = json!("open"),
                    "a spent automatic allowance" => {
                        db.retry_events.insert(INFRA_EVENT.to_string(), json!({
                            "event_id": INFRA_EVENT.to_string(), "owner_id": "owner", "project_alias": PROJECT,
                            "scope_kind": "native_workflow", "scope_id": native_workflow_id().to_string(),
                            "kind": "infrastructure", "status": "open", "source_id": format!("review:{REVIEW}"),
                            "phase_id": format!("infrastructure.native-ci-context.{AUTHOR_ATTEMPT}"),
                            "used": 20, "limit": 20,
                        }));
                    }
                    other => return Err(format!("unexpected evidence variation: {other}")),
                }
            }
            match args[0].as_str() {
                "a stale revision" => world.revision = 6,
                "a process that already started" | "a different proof digest" => world.mismatch = true,
                "no retry event support" => world.retry_events = false,
                _ => {}
            }
            world.baseline = world.snapshot();
            world.recover();
            Ok(())
        })
        .when("a completed request is sent again with {}", |world, args| {
            world.recover();
            world.first = Some(world.receipt()?.clone());
            match args[0].as_str() {
                "the same fields" => {}
                "a different note" => world.note = "A different operator request.".into(),
                "missing review evidence" => {
                    let mut db = lock_db(world.db());
                    db.actions.values_mut().find(|row| ["postfix_verification_queued", "native_ci_reprepare_queued"]
                        .iter().any(|status| row["finish_receipt"]["status"] == *status))
                        .unwrap()["finish_receipt"] = Value::Null;
                }
                other => return Err(format!("unexpected replay variation: {other}")),
            }
            world.baseline = world.snapshot();
            world.recover();
            Ok(())
        })
        .then("one new review retains the stopped source and requests verification", |world, _| queued(world))
        .then("the saved review receipt returns without collecting proof again", |world, _| {
            ensure(Some(world.receipt()?) == world.first.as_ref() && world.snapshot() == world.baseline
                && world.observed.borrow().proof_calls == 1, "exact replay must reuse its durable effects")
        })
        .then("verification is rejected with status {} and code {} without effects", |world, args| {
            let status = args[0].parse().map_err(|_| "invalid status".to_string())?;
            ensure(world.result.as_ref() == Some(&Err(WorkError::rejected(status, &args[1]))),
                &format!("expected {status} {}, got {:?}", args[1], world.result))?;
            ensure(world.snapshot() == world.baseline, "the rejected transition must leave no persistent effects")?;
            if world.postfix && world.observed.borrow().proof_calls == 1
                && world.first.is_none() {
                ensure(world.observed.borrow().reviews_at_release == [1], "failed recovery must release the ledger with original review history")?;
            }
            Ok(())
        });
    let report = verify(
        include_str!("../../features/saga_native_ci_recovery.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 24);
}
