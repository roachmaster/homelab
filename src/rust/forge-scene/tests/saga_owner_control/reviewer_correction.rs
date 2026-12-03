use super::*;
use forge_work::peer_review::{parse_review_target, validate_live_review_verdict};
use forge_work::reviewer_correction::{
    ReviewerCorrectionProvider, CORRECTION_POLICY, LEGACY_REASON, MAX_CORRECTIONS,
};
use forge_work::workflow::{CorrectionContext, ReviewerCorrectionHook};
use forge_work::workflow_tx::WorkflowTxFactory;

const CRITIC_STOP: Uuid = Uuid::from_u128(741);
const CRITIC_WORKSPACE: &str = "8989898989898989898989898989898989898989898989898989898989898989";
const CRITIC_UNIT: &str = "forge-reviewer-fixture.scope";
const KEY: &str = "owner-reviewer-correction";

fn correction_rows(automatic: bool) -> SharedDb {
    let db = seed();
    let mut state = lock_db(&db);
    let workflow_id = native_workflow_id().to_string();
    let workflow = state.workflows.get_mut(&workflow_id).unwrap();
    workflow["enabled"] = json!(automatic);
    workflow["phase"] = json!(if automatic {
        "code_review"
    } else {
        "escalated"
    });
    workflow["escalation_reason"] = json!(if automatic { "" } else { LEGACY_REASON });

    let findings = json!([
        {"finding_id": "source-bound", "category": "source", "summary": "Check source identity.", "status": "open"},
        {"finding_id": "gate-bound", "category": "source", "summary": "Check gate identity.", "status": "verified"},
    ]);
    let findings = json!(forge_work::feedback::validate_findings(&findings, false).unwrap());
    let peer = state.workflow_reviews.get_mut(&PEER.to_string()).unwrap();
    let mut target: Value = serde_json::from_str(peer["target_json"].as_str().unwrap()).unwrap();
    target["findings"] = findings.clone();
    let target_json = target.to_string();
    let target_hash = sha256_hex(target_json.as_bytes());
    let mut verdict: Value = serde_json::from_str(peer["verdict_json"].as_str().unwrap()).unwrap();
    verdict["decision"] = json!("approve");
    verdict["summary"] = json!("The candidate is acceptable.");
    verdict["findings"] = json!([]);
    verdict["context_sha256"] = json!(target_hash);
    let verdict_json = verdict.to_string();
    let verdict_hash = sha256_hex(verdict_json.as_bytes());
    peer["target_json"] = json!(target_json);
    peer["target_sha256"] = json!(target_hash);
    peer["status"] = json!(if automatic { "reviewing" } else { "escalated" });
    for key in [
        "reviewer_attempt_id",
        "reviewer_result_sha256",
        "verdict_json",
        "verdict_sha256",
    ] {
        peer[key] = Value::Null;
    }
    let critic = state.tasks.get_mut(&CRITIC_TASK.to_string()).unwrap();
    critic["workflow_required"] = json!(true);
    critic["status"] = json!("awaiting_review");
    critic["revision"] = json!(4);
    critic["base_revision"] = target["base_revision"].clone();
    critic["review_target_sha256"] = json!(target_hash);
    let attempt = state.attempts.get_mut(&CRITIC_ATTEMPT.to_string()).unwrap();
    attempt["content"] = json!(verdict_json);
    attempt["result_sha256"] = json!(verdict_hash);
    attempt["review_target_sha256"] = json!(target_hash);
    attempt["phase"] = json!("stopped");
    attempt["unit_name"] = json!(CRITIC_UNIT);
    attempt["agent_profile"] = json!("codex-reviewer");
    attempt["started_at"] = json!("2026-11-27T00:59:00+00:00");
    attempt["published_at"] = json!(REVIEWED_AT);
    attempt["reservation_active"] = json!(false);
    let review = state.reviews.get_mut(&REVIEW.to_string()).unwrap();
    review["findings"] = findings;
    review["verified_finding_ids"] = json!(["gate-bound"]);
    review["finish_token"] = json!("finished-local-review");
    review["finish_receipt"] = json!({
        "status": "awaiting_review", "review_id": REVIEW.to_string(),
        "outcome": { "disposition": "awaiting_review", "verification": review["verification"],
            "candidate_commit": review["candidate_commit"], "gate_manifest_sha256": review["gate_manifest_sha256"] }
    });
    let action = state.actions.get_mut(&PEER_ACTION.to_string()).unwrap();
    action["source_key"] = json!(format!("{CRITIC_ATTEMPT}:{verdict_hash}"));
    action["status"] = json!(if automatic { "leased" } else { "handoff" });
    action["lease_token"] = json!(automatic.then_some("fixture-decision-lease"));
    action["finish_token"] = Value::Null;
    action["finish_receipt"] = Value::Null;
    state.receipts.insert(CRITIC_STOP.to_string(), json!({
        "receipt_id": CRITIC_STOP.to_string(), "owner_id": "owner", "project_alias": PROJECT,
        "task_id": CRITIC_TASK.to_string(), "attempt_id": CRITIC_ATTEMPT.to_string(),
        "task_revision": 4, "workspace_digest": CRITIC_WORKSPACE, "created_at": STOPPED_AT,
        "stop_proof": {"checked_at": STOPPED_AT, "scope_stopped": true, "source": "systemd", "unit_name": CRITIC_UNIT},
    }));
    drop(state);
    db
}

fn correction_request() -> ReviewerCorrectionResume {
    ReviewerCorrectionResume {
        project_alias: PROJECT.into(),
        task_id: CRITIC_TASK,
        expected_revision: 4,
        agent_profile: "codex-reviewer".into(),
        reconciliation_receipt_id: CRITIC_STOP,
        idempotency_key: KEY.into(),
        note: "Return the incomplete approval to the independent reviewer.".into(),
    }
}

fn correction_provider(db: SharedDb, retry_events: bool) -> ReviewerCorrectionProvider {
    let native = World {
        db: Some(db),
        ..World::default()
    };
    ReviewerCorrectionProvider::new(Rc::new(
        native.native_store_with_retry_events(repair_policy(), retry_events),
    ))
}

fn corrections(state: &SagaDb) -> impl Iterator<Item = &Value> {
    state.actions.values().filter(|row| {
        row["source_key"]
            .as_str()
            .is_some_and(|key| key.starts_with("peer-reviewer-correction:"))
    })
}

fn set_prior_corrections(state: &mut SagaDb, count: i64) {
    for index in 0..count {
        let action = Uuid::from_u128(800 + index as u128).to_string();
        let attempt = Uuid::from_u128(900 + index as u128);
        state.actions.insert(action.clone(), json!({
            "action_id": action, "workflow_id": native_workflow_id().to_string(),
            "workflow_review_id": PEER.to_string(), "project_alias": PROJECT, "owner_id": "owner",
            "kind": "decide", "status": "completed",
            "source_key": format!("peer-reviewer-correction:{PEER}:{attempt}"),
        }));
    }
}

#[derive(Default)]
struct Correction {
    db: Option<SharedDb>,
    command: Option<ReviewerCorrectionResume>,
    result: Option<Result<Option<Value>, WorkError>>,
    first: Option<Value>,
    before: Value,
}

impl Correction {
    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }

    fn capture(&mut self) {
        let db = lock_db(self.db());
        let snapshot = json!({
            "workflow": persisted(&db), "retry_events": db.retry_events, "publications": db.publications,
        });
        drop(db);
        self.before = snapshot;
    }

    fn submit(&mut self) {
        self.result = Some(
            correction_provider(self.db().clone(), true).resume(self.command.as_ref().unwrap()),
        );
    }

    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(Some(receipt))) => Ok(receipt),
            other => Err(format!("expected a correction receipt, got {other:?}")),
        }
    }

    fn submit_once(&mut self) -> Result<(), String> {
        self.submit();
        self.first = Some(self.receipt()?.clone());
        self.capture();
        Ok(())
    }

    fn run_verdict_hook(&mut self, original_action: Value) -> Result<(), String> {
        let db = self.db().clone();
        let (workflow, review, author, critic, result) = {
            let state = lock_db(&db);
            (
                state.workflows[&native_workflow_id().to_string()].clone(),
                state.workflow_reviews[&PEER.to_string()].clone(),
                state.tasks[&blocked_task_id().to_string()].clone(),
                state.tasks[&CRITIC_TASK.to_string()].clone(),
                state.attempts[&CRITIC_ATTEMPT.to_string()].clone(),
            )
        };
        let target = parse_review_target(
            review["target_json"].as_str().unwrap().as_bytes(),
            review["target_sha256"].as_str().unwrap(),
        )
        .map_err(|error| format!("read correction target: {error:?}"))?;
        let incomplete =
            validate_live_review_verdict(result["content"].as_str().unwrap().as_bytes(), &target)
                .expect_err("the fixture verdict must be incomplete")
                .incomplete
                .expect("the fixture approval must omit a required finding");
        let provider = correction_provider(db.clone(), false);
        self.result = Some(
            SagaTxFactory { db }
                .run(false, &mut |tx| {
                    provider.correct(
                        CorrectionContext {
                            tx,
                            workflow: &workflow,
                            review: &review,
                            task: &author,
                            critic: &critic,
                            result: &result,
                            action: &original_action,
                        },
                        &incomplete,
                    )
                })
                .map(Some),
        );
        Ok(())
    }
}

fn queued(world: &Correction, expected_number: i64) -> Result<(), String> {
    let receipt = world.receipt()?;
    let state = lock_db(world.db());
    let critic = &state.tasks[&CRITIC_TASK.to_string()];
    let peer = &state.workflow_reviews[&PEER.to_string()];
    let workflow = &state.workflows[&native_workflow_id().to_string()];
    let source_key = format!("peer-reviewer-correction:{PEER}:{CRITIC_ATTEMPT}");
    let action = corrections(&state)
        .find(|row| row["source_key"] == source_key)
        .ok_or_else(|| "no durable correction action for the stopped attempt".to_string())?;
    let event = state.task_events(CRITIC_TASK);
    ensure(
        receipt["base_revision"] == 4 && receipt["revision"] == 5
            && receipt["task_id"] == CRITIC_TASK.to_string() && receipt["status"] == "queued"
            && critic["status"] == "queued" && critic["revision"] == 5
            && critic["agent_profile"] == "codex-reviewer" && critic["mode"] == "review"
            && critic["resume_workspace_digest"] == CRITIC_WORKSPACE
            && critic["latest_attempt_id"] == CRITIC_ATTEMPT.to_string()
            && workflow["enabled"] == true && workflow["phase"] == "code_review"
            && peer["status"] == "reviewing" && peer["verdict_json"].is_null()
            && action["status"] == "completed" && action["intent"]["policy"] == CORRECTION_POLICY
            && action["intent"]["correction_number"] == expected_number
            && action["intent"]["required_finding_ids"] == json!(["source-bound"])
            && action["intent"]["missing_finding_ids"] == json!(["source-bound"])
            && action["intent"]["target_sha256"] == peer["target_sha256"]
            && action["intent"]["automatic_allowance_renewed"] == false
            && action["finish_receipt"]["receipt"] == *receipt
            && event.len() == 1 && event[0]["kind"] == "resumed"
            && event[0]["payload"]["workspace_digest"] == CRITIC_WORKSPACE
            && event[0]["payload"]["note"].as_str().is_some_and(|note| note.contains("source-bound"))
            && state.job_notifications == 1
            && state.tasks[&blocked_task_id().to_string()] == world.before["workflow"]["tasks"][blocked_task_id().to_string()]
            && json!(state.reviews) == world.before["workflow"]["reviews"]
            && json!(state.attempts) == world.before["workflow"]["attempts"],
        "correction must preserve the source, proofs and budget while queuing only the same reviewer task",
    )
}

fn rejected(world: &Correction, status: u16, code: &str) -> Result<(), String> {
    ensure(
        world.result.as_ref() == Some(&Err(WorkError::rejected(status, code))),
        &format!("expected {status} {code}, got {:?}", world.result),
    )?;
    let state = lock_db(world.db());
    ensure(
        persisted(&state) == world.before["workflow"]
            && json!(state.retry_events) == world.before["retry_events"]
            && json!(state.publications) == world.before["publications"],
        "rejection must preserve workflow, review, attempts, retry events, receipts and notifications",
    )
}

#[test]
fn native_reviewer_correction_contract() {
    let steps = Steps::<Correction>::new()
        .given(
            "the owner can correct a stopped reviewer with incomplete approval",
            |world, _| {
                world.db = Some(correction_rows(false));
                world.command = Some(correction_request());
                world.capture();
                Ok(())
            },
        )
        .given(
            "the coordinator can correct an incomplete approval under its decision lease",
            |world, _| {
                world.db = Some(correction_rows(true));
                world.capture();
                Ok(())
            },
        )
        .when("the owner requests the correction", |world, _| {
            world.submit();
            Ok(())
        })
        .when(
            "the owner requests a correction after one prior correction",
            |world, _| {
                set_prior_corrections(&mut lock_db(world.db()), 1);
                world.capture();
                world.submit();
                Ok(())
            },
        )
        .when("the owner requests a correction with {}", |world, args| {
            let command = world.command.as_mut().unwrap();
            match args[0].as_str() {
                "a stale revision" => command.expected_revision -= 1,
                "an invalid key" => command.idempotency_key.push(' '),
                "a wrong reviewer" => command.agent_profile = "agy-author".into(),
                "a different receipt" => command.reconciliation_receipt_id = STOP_RECEIPT,
                other => return Err(format!("unknown command variation: {other}")),
            }
            world.submit();
            Ok(())
        })
        .when(
            "the owner requests a correction while the evidence shows {}",
            |world, args| {
                {
                    let mut state = lock_db(world.db());
                    match args[0].as_str() {
                        "a different stop unit" => {
                            state.receipts.get_mut(&CRITIC_STOP.to_string()).unwrap()
                                ["stop_proof"]["unit_name"] = json!("different.scope")
                        }
                        "proof older than the escalation" => {
                            state.workflow_reviews.get_mut(&PEER.to_string()).unwrap()
                                ["updated_at"] = json!("2026-11-27T01:02:00+00:00")
                        }
                        "a live author attempt" => {
                            state.attempts.get_mut(&AUTHOR_ATTEMPT.to_string()).unwrap()
                                ["reservation_active"] = json!(true)
                        }
                        "an active publication" => {
                            state.publications.insert("fixture-publication".into(), json!({
                            "task_id": blocked_task_id().to_string(), "status": "publishing",
                        }));
                        }
                        "an unrelated historical escalation" => {
                            state
                                .workflows
                                .get_mut(&native_workflow_id().to_string())
                                .unwrap()["escalation_reason"] = json!("unrelated escalation")
                        }
                        "no handoff evidence" => {
                            state.actions.get_mut(&PEER_ACTION.to_string()).unwrap()
                                ["finish_receipt"] = json!({"status": "completed"})
                        }
                        "a changed approved plan" => {
                            state.attempts.get_mut(&PLAN_ATTEMPT.to_string()).unwrap()["content"] =
                                json!("An unrelated plan.")
                        }
                        "unconfirmed verification cleanup" => {
                            state.reviews.get_mut(&REVIEW.to_string()).unwrap()["verification"]
                                ["cleanup_confirmed"] = json!(false)
                        }
                        "no ready reviewer" => state.readiness.clear(),
                        "a spent correction budget" => {
                            set_prior_corrections(&mut state, MAX_CORRECTIONS)
                        }
                        other => return Err(format!("unknown evidence variation: {other}")),
                    }
                }
                world.capture();
                world.submit();
                Ok(())
            },
        )
        .when(
            "the coordinator requests a correction with {}",
            |world, args| {
                let action = {
                    let mut state = lock_db(world.db());
                    let action = state.actions[&PEER_ACTION.to_string()].clone();
                    match args[0].as_str() {
                        "the current lease" => {}
                        "an expired lease" => {
                            state.actions.get_mut(&PEER_ACTION.to_string()).unwrap()
                                ["lease_token"] = Value::Null
                        }
                        "a spent correction budget" => {
                            set_prior_corrections(&mut state, MAX_CORRECTIONS)
                        }
                        other => return Err(format!("unknown coordinator variation: {other}")),
                    }
                    action
                };
                world.capture();
                world.run_verdict_hook(action)
            },
        )
        .then(
            "the same reviewer task is queued with the stored correction",
            |world, _| queued(world, 1),
        )
        .then(
            "the prior correction consumes allowance in the current retry event",
            |world, _| {
                queued(world, 2)?;
                let state = lock_db(world.db());
                let event = state
                    .retry_events
                    .values()
                    .next()
                    .ok_or_else(|| "missing retry event".to_string())?;
                ensure(
                    event["used"] == 2
                        && event["kind"] == "reviewer_correction"
                        && event["status"] == "reserved"
                        && event["source_id"] == CRITIC_ATTEMPT.to_string(),
                    "the retry event must adopt the prior correction before reserving this one",
                )
            },
        )
        .then(
            "the exhausted workflow hands off without queuing another reviewer attempt",
            |world, _| {
                let receipt = world.receipt()?;
                let state = lock_db(world.db());
                ensure(
                    receipt["status"] == "escalated"
                        && receipt["reason"] == "reviewer_correction_exhausted"
                        && state.workflows[&native_workflow_id().to_string()]["enabled"] == false
                        && state.workflow_reviews[&PEER.to_string()]["status"] == "escalated"
                        && state.tasks[&CRITIC_TASK.to_string()]["revision"] == 4
                        && state.control_receipts.is_empty()
                        && state.job_notifications == 0
                        && corrections(&state).count() as i64 == MAX_CORRECTIONS,
                    "the allowance cap must escalate before writing another correction",
                )
            },
        )
        .then(
            "the correction is rejected with status {} and code {} without effects",
            |world, args| {
                rejected(
                    world,
                    args[0].parse().map_err(|_| "invalid status".to_string())?,
                    &args[1],
                )
            },
        );
    let report = verify(
        include_str!("../../features/saga_reviewer_correction.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 19);
}

#[test]
fn native_reviewer_correction_replay_contract() {
    let steps = Steps::<Correction>::new()
        .given(
            "the owner needs to recover a previously queued reviewer correction",
            |world, _| {
                world.db = Some(correction_rows(false));
                world.command = Some(correction_request());
                world.submit_once()
            },
        )
        .when(
            "the identical recorded request is sent again",
            |world, _| {
                world.submit();
                Ok(())
            },
        )
        .when("the recorded request is replayed with {}", |world, args| {
            {
                let mut state = lock_db(world.db());
                let action = state
                    .actions
                    .values_mut()
                    .find(|row| row["intent"]["policy"] == CORRECTION_POLICY)
                    .unwrap();
                match args[0].as_str() {
                    "a legacy control receipt" => {
                        let digest = action["intent"]["resume_intent_digest"].clone();
                        state.control_receipts.values_mut().next().unwrap()["intent_digest"] =
                            digest;
                    }
                    "a different finish receipt" => {
                        action["finish_receipt"]["receipt"]["revision"] = json!(99)
                    }
                    "an invalid control digest" => {
                        state.control_receipts.values_mut().next().unwrap()["intent_digest"] =
                            json!("f".repeat(64))
                    }
                    "a missing control receipt" => state.control_receipts.clear(),
                    "a conflicting request note" => {}
                    other => return Err(format!("unknown replay variation: {other}")),
                }
            }
            if args[0] == "a conflicting request note" {
                world.command.as_mut().unwrap().note = "A different owner intent.".into();
            }
            world.capture();
            world.submit();
            Ok(())
        })
        .then(
            "the original correction receipt is returned without duplicate effects",
            |world, _| {
                let receipt = world.receipt()?;
                let state = lock_db(world.db());
                ensure(
                    Some(receipt) == world.first.as_ref()
                        && persisted(&state) == world.before["workflow"]
                        && json!(state.retry_events) == world.before["retry_events"],
                    "exact replay must preserve all previously persisted effects",
                )
            },
        )
        .then(
            "the replay is rejected with code {} without effects",
            |world, args| rejected(world, 409, &args[0]),
        );
    let report = verify(
        include_str!("../../features/saga_reviewer_correction_replay.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 6);
}
