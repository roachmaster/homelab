use super::*;
use forge_work::peer_review::{parse_review_target, validate_live_review_verdict};
use forge_work::superseding_review::{
    SupersedingReviewProvider, SUPERSEDING_LEGACY_REASON, SUPERSEDING_POLICY,
};
use forge_work::workflow::{CorrectionContext, SupersedingHook};
use forge_work::workflow_tx::WorkflowTxFactory;

const CRITIC_RECEIPT: Uuid = Uuid::from_u128(1011);
const ROOT_REVIEW: Uuid = Uuid::from_u128(1012);
const RETRY_EVENT: Uuid = Uuid::from_u128(1013);
const CRITIC_SCOPE: &str = "forge-reviewer-fixture.scope";

#[derive(Clone, Copy, Default)]
enum Artifact {
    #[default]
    Context,
    PlanFinding,
    MisplacedAttestation,
    Clean,
    WrongRevision,
}

impl Artifact {
    fn phase(self) -> &'static str {
        if matches!(self, Self::PlanFinding) {
            "plan_review"
        } else {
            "code_review"
        }
    }
    fn diagnostic(self) -> &'static str {
        match self {
            Self::PlanFinding => "plan_revision_findings_incomplete",
            Self::MisplacedAttestation => "revision_attestations_not_empty",
            _ => "context_digest_transcription",
        }
    }
}

fn review_rows(legacy: bool, artifact: Artifact) -> SharedDb {
    let db = seed();
    let mut state = lock_db(&db);
    state.superseding_schema = true;
    let workflow_key = native_workflow_id().to_string();
    let workflow = state.workflows.get_mut(&workflow_key).unwrap();
    workflow["enabled"] = json!(!legacy);
    workflow["phase"] = json!(if legacy {
        "escalated"
    } else {
        artifact.phase()
    });
    workflow["escalation_reason"] = json!(if legacy {
        SUPERSEDING_LEGACY_REASON
    } else {
        ""
    });
    let plan_recipe = workflow["snapshot"]["recipes"]["author_plan"].clone();
    let is_plan = matches!(artifact, Artifact::PlanFinding);

    let peer = state.workflow_reviews.get_mut(&PEER.to_string()).unwrap();
    let mut target: Value = serde_json::from_str(peer["target_json"].as_str().unwrap()).unwrap();
    let mut verdict: Value = serde_json::from_str(peer["verdict_json"].as_str().unwrap()).unwrap();
    match artifact {
        Artifact::PlanFinding => {
            target["target_kind"] = json!("plan");
            for field in [
                "review_id",
                "plan_decision_id",
                "candidate_commit",
                "gate_manifest_sha256",
                "workspace_digest",
                "verification",
                "approved_plan",
                "integration_base",
            ] {
                target[field] = Value::Null;
            }
            verdict["target_kind"] = json!("plan");
            peer["target_kind"] = json!("plan");
            for field in [
                "source_review_id",
                "candidate_commit",
                "gate_manifest_sha256",
            ] {
                peer[field] = Value::Null;
            }
        }
        Artifact::MisplacedAttestation => {
            let findings = json!([{"finding_id": "reported", "category": "source", "summary": "Inspect the reported source."}]);
            target["findings"] =
                json!(forge_work::feedback::validate_findings(&findings, false).unwrap());
            verdict["attested_finding_ids"] = json!(["reported"]);
        }
        Artifact::WrongRevision => {
            target["source_revision"] = json!(8);
            verdict["source_revision"] = json!(8);
        }
        Artifact::Context | Artifact::Clean => {}
    }
    let target_json = target.to_string();
    let target_hash = sha256_hex(target_json.as_bytes());
    verdict["context_sha256"] = if matches!(artifact, Artifact::Context | Artifact::WrongRevision) {
        json!("f".repeat(64))
    } else {
        json!(target_hash)
    };
    let verdict_json = verdict.to_string();
    let verdict_hash = sha256_hex(verdict_json.as_bytes());
    peer["owner_id"] = json!("owner");
    peer["project_alias"] = json!(PROJECT);
    peer["status"] = json!(if legacy { "escalated" } else { "reviewing" });
    peer["target_json"] = json!(target_json);
    peer["target_sha256"] = json!(target_hash);
    peer["review_generation"] = json!(0);
    for field in [
        "verdict_json",
        "verdict_sha256",
        "reviewer_result_sha256",
        "reviewer_attempt_id",
    ] {
        peer[field] = Value::Null;
    }

    let author = state.tasks.get_mut(&blocked_task_id().to_string()).unwrap();
    author["prompt"] = target["request_prompt"].clone();
    author["acceptance_criteria"] = target["acceptance_criteria"].clone();
    if is_plan {
        author["mode"] = json!("plan");
        author["pinned_recipe"] = plan_recipe["recipe"].clone();
        author["recipe_digest"] = plan_recipe["digest"].clone();
    }
    let author_attempt = state.attempts.get_mut(&AUTHOR_ATTEMPT.to_string()).unwrap();
    author_attempt["workflow_id"] = json!(workflow_key);
    author_attempt["agent_profile"] = json!("agy-author");
    author_attempt["outcome"] = json!("awaiting_review");
    author_attempt["started_at"] = json!(REVIEWED_AT);
    if is_plan {
        author_attempt["pinned_recipe"] = plan_recipe["recipe"].clone();
        author_attempt["recipe_digest"] = plan_recipe["digest"].clone();
        state.reviews.remove(&REVIEW.to_string());
    } else {
        let local = state.reviews.get_mut(&REVIEW.to_string()).unwrap();
        local["findings"] = target["findings"].clone();
        local["finish_token"] = json!("trusted-source-finish");
        local["finish_receipt"] = json!({
            "status": "awaiting_review", "review_id": REVIEW.to_string(),
            "outcome": { "disposition": "awaiting_review", "verification": local["verification"],
                "candidate_commit": local["candidate_commit"], "gate_manifest_sha256": local["gate_manifest_sha256"] }
        });
    }
    let critic = state.tasks.get_mut(&CRITIC_TASK.to_string()).unwrap();
    critic["status"] = json!("awaiting_review");
    critic["revision"] = json!(4);
    critic["review_target_sha256"] = json!(target_hash);
    let attempt = state.attempts.get_mut(&CRITIC_ATTEMPT.to_string()).unwrap();
    attempt["content"] = json!(verdict_json);
    attempt["result_sha256"] = json!(verdict_hash);
    attempt["review_target_sha256"] = json!(target_hash);
    attempt["phase"] = json!("stopped");
    attempt["outcome"] = json!("awaiting_review");
    attempt["unit_name"] = json!(CRITIC_SCOPE);
    attempt["agent_profile"] = json!("codex-reviewer");
    attempt["started_at"] = json!(REVIEWED_AT);
    attempt["published_at"] = json!(REVIEWED_AT);
    attempt["reservation_active"] = json!(false);
    state.receipts.get_mut(&STOP_RECEIPT.to_string()).unwrap()["owner_id"] = json!("owner");
    state.receipts.get_mut(&STOP_RECEIPT.to_string()).unwrap()["project_alias"] = json!(PROJECT);
    state.receipts.insert(CRITIC_RECEIPT.to_string(), json!({
        "receipt_id": CRITIC_RECEIPT.to_string(), "owner_id": "owner", "project_alias": PROJECT,
        "task_id": CRITIC_TASK.to_string(), "attempt_id": CRITIC_ATTEMPT.to_string(),
        "task_revision": 4, "created_at": STOPPED_AT,
        "stop_proof": { "scope_stopped": true, "source": "systemd", "checked_at": STOPPED_AT, "unit_name": CRITIC_SCOPE },
    }));
    let action = state.actions.get_mut(&PEER_ACTION.to_string()).unwrap();
    action["source_key"] = json!(format!("{CRITIC_ATTEMPT}:{verdict_hash}"));
    action["status"] = json!(if legacy { "handoff" } else { "leased" });
    action["lease_token"] = json!((!legacy).then_some("review-superseding-lease"));
    action["finish_token"] = Value::Null;
    action["finish_receipt"] = Value::Null;
    drop(state);
    db
}

fn provider(db: SharedDb, retry_events: bool) -> SupersedingReviewProvider {
    let world = World {
        db: Some(db),
        ..World::default()
    };
    SupersedingReviewProvider::new(Rc::new(
        world.native_store_with_retry_events(repair_policy(), retry_events),
    ))
}

#[derive(Default)]
struct Replacement {
    db: Option<SharedDb>,
    baseline: Value,
    first: Option<Value>,
    result: Option<Result<Option<Value>, WorkError>>,
    artifact: Artifact,
    retry_events: bool,
}

impl Replacement {
    fn db(&self) -> &SharedDb {
        self.db.as_ref().unwrap()
    }

    fn start(&mut self, legacy: bool, artifact: Artifact) {
        self.db = Some(review_rows(legacy, artifact));
        self.artifact = artifact;
        self.retry_events = true;
        self.baseline = self.snapshot();
    }

    fn snapshot(&self) -> Value {
        let state = lock_db(self.db());
        json!({"durable": persisted(&state), "retry_events": state.retry_events, "publications": state.publications})
    }

    fn live(&mut self, wrong_lease: bool) -> Result<(), String> {
        let db = self.db().clone();
        let (workflow, peer, author, critic, result, mut action) = {
            let state = lock_db(&db);
            (
                state.workflows[&native_workflow_id().to_string()].clone(),
                state.workflow_reviews[&PEER.to_string()].clone(),
                state.tasks[&blocked_task_id().to_string()].clone(),
                state.tasks[&CRITIC_TASK.to_string()].clone(),
                state.attempts[&CRITIC_ATTEMPT.to_string()].clone(),
                state.actions[&PEER_ACTION.to_string()].clone(),
            )
        };
        if wrong_lease {
            action["lease_token"] = json!("stale-lease");
        }
        let target = parse_review_target(
            peer["target_json"].as_str().unwrap().as_bytes(),
            peer["target_sha256"].as_str().unwrap(),
        )
        .map_err(|error| format!("{error:?}"))?;
        let error =
            validate_live_review_verdict(result["content"].as_str().unwrap().as_bytes(), &target)
                .expect_err("the live fixture must carry a rejected verdict artifact");
        let recovery = provider(db.clone(), self.retry_events);
        self.result = Some(
            SagaTxFactory { db }
                .run(false, &mut |tx| {
                    recovery
                        .correct(
                            CorrectionContext {
                                tx,
                                workflow: &workflow,
                                review: &peer,
                                task: &author,
                                critic: &critic,
                                result: &result,
                                action: &action,
                            },
                            &error,
                        )
                        .map(|receipt| receipt.unwrap_or(Value::Null))
                })
                .map(|value| (!value.is_null()).then_some(value)),
        );
        Ok(())
    }

    fn scan(&mut self) -> Result<bool, String> {
        provider(self.db().clone(), self.retry_events)
            .recover()
            .map_err(|error| error.to_string())
    }

    fn receipt(&self) -> Result<&Value, String> {
        match self.result.as_ref() {
            Some(Ok(Some(receipt))) => Ok(receipt),
            other => Err(format!("expected a replacement receipt, got {other:?}")),
        }
    }
}

fn queued(world: &Replacement) -> Result<(), String> {
    let state = lock_db(world.db());
    let workflow = &state.workflows[&native_workflow_id().to_string()];
    let old = &state.workflow_reviews[&PEER.to_string()];
    let action = state
        .actions
        .values()
        .find(|row| row["intent"]["policy"] == SUPERSEDING_POLICY)
        .ok_or_else(|| {
            format!(
                "no completed replacement action, response {:?}",
                world.result
            )
        })?;
    let receipt = &action["finish_receipt"]["receipt"];
    if world.result.is_some() {
        ensure(
            world.receipt()? == receipt,
            "the receipt must match the durable action",
        )?;
    }
    let id = receipt["workflow_review_id"].as_str().unwrap();
    let new = &state.workflow_reviews[id];
    let queue: Vec<_> = state
        .actions
        .values()
        .filter(|row| row["workflow_review_id"] == id)
        .collect();
    let original = &world.baseline["durable"]["workflow_reviews"][PEER.to_string()];
    let event = state.events.last().unwrap();
    ensure(
        id != PEER.to_string() && new["supersedes_review_id"] == PEER.to_string()
            && new["status"] == "pending" && old["status"] == "escalated"
            && new["review_generation"].as_i64() == Some(original["review_generation"].as_i64().unwrap() + 1)
            && ["source_attempt_id", "source_review_id", "source_task_id", "source_revision",
                "source_result_sha256", "candidate_commit", "gate_manifest_sha256"]
                .iter().all(|field| new[*field] == old[*field])
            && old["target_json"] == original["target_json"] && old["target_sha256"] == original["target_sha256"]
            && new["verdict_json"].is_null() && new["reviewer_task_id"].is_null()
            && workflow["phase"] == world.artifact.phase() && workflow["enabled"] == true
            && receipt["approval_granted"] == false && receipt["diagnostic"]["reason"] == world.artifact.diagnostic()
            && receipt["retry_event"]["used"] == 1
            && action["status"] == "completed" && queue.len() == 1
            && queue[0]["kind"] == "review" && queue[0]["status"] == "pending"
            && state.job_notifications == 1 && event["kind"] == "checkpoint"
            && event["payload"]["stage"] == "superseding_review_queued"
            && event["payload"]["workflow_review_id"] == id
            && json!(state.tasks) == world.baseline["durable"]["tasks"]
            && json!(state.attempts) == world.baseline["durable"]["attempts"]
            && json!(state.reviews) == world.baseline["durable"]["reviews"],
        "the replacement must keep the original code or plan, stopped attempts, and poisoned verdict evidence",
    )
}

#[test]
fn native_superseding_review_contract() {
    let steps = Steps::<Replacement>::new()
        .given("the coordinator can replace an independent review with a recognized protocol defect", |world, _| {
            world.start(false, Artifact::Context);
            Ok(())
        })
        .given("the coordinator can recover an escalated peer review with stored evidence", |world, _| {
            world.start(true, Artifact::Context);
            Ok(())
        })
        .when("the coordinator processes {}", |world, args| {
            match args[0].as_str() {
                "a context digest transcription" => {}
                "misplaced known revision attestations" => world.start(false, Artifact::MisplacedAttestation),
                "plan findings without actionable details" => world.start(false, Artifact::PlanFinding),
                "a rehashed target with the wrong source revision" => world.start(false, Artifact::WrongRevision),
                "a stale deciding lease" => {}
                "a missing reviewer stop proof" => {
                    lock_db(world.db()).receipts.remove(&CRITIC_RECEIPT.to_string());
                }
                "changed trusted source bytes" => lock_db(world.db()).attempts.get_mut(&AUTHOR_ATTEMPT.to_string())
                    .unwrap()["content"] = json!("An unexpected source artifact."),
                "unconfirmed local cleanup" => lock_db(world.db()).reviews.get_mut(&REVIEW.to_string())
                    .unwrap()["verification"]["cleanup_confirmed"] = json!(false),
                "an unrelated pending action" => {
                    lock_db(world.db()).actions.insert("other-action".into(), json!({
                        "workflow_id": native_workflow_id().to_string(), "status": "pending",
                    }));
                }
                "an earlier review generation" => {
                    let mut state = lock_db(world.db());
                    let parent = state.workflow_reviews[&PEER.to_string()].clone();
                    state.workflow_reviews.insert(ROOT_REVIEW.to_string(), json!({
                        "workflow_review_id": ROOT_REVIEW.to_string(), "workflow_id": parent["workflow_id"],
                        "review_generation": 0, "status": "escalated",
                    }));
                    let peer = state.workflow_reviews.get_mut(&PEER.to_string()).unwrap();
                    peer["review_generation"] = json!(1);
                    peer["supersedes_review_id"] = json!(ROOT_REVIEW.to_string());
                }
                "a cyclic review generation" => {
                    let mut state = lock_db(world.db());
                    let peer = state.workflow_reviews.get_mut(&PEER.to_string()).unwrap();
                    peer["review_generation"] = json!(1);
                    peer["supersedes_review_id"] = json!(PEER.to_string());
                }
                "an exhausted reviewer correction event" => {
                    let mut state = lock_db(world.db());
                    let digest = state.attempts[&CRITIC_ATTEMPT.to_string()]["result_sha256"].clone();
                    state.retry_events.insert(RETRY_EVENT.to_string(), json!({
                        "event_id": RETRY_EVENT.to_string(), "owner_id": "owner", "project_alias": PROJECT,
                        "scope_kind": "native_workflow", "scope_id": native_workflow_id().to_string(),
                        "kind": "reviewer_correction", "source_id": CRITIC_ATTEMPT.to_string(),
                        "digest": digest, "phase_id": format!("reviewer_correction.{PEER}"),
                        "status": "open", "used": 20, "limit": 20,
                    }));
                }
                other => return Err(format!("unexpected review case: {other}")),
            }
            world.baseline = world.snapshot();
            world.live(args[0] == "a stale deciding lease")
        })
        .when("the legacy scan sees {}", |world, args| {
            match args[0].as_str() {
                "a classified review" => {}
                "a valid verdict" => world.start(true, Artifact::Clean),
                "an old schema" => lock_db(world.db()).superseding_schema = false,
                "disabled retry events" => world.retry_events = false,
                "no ready reviewer" => lock_db(world.db()).readiness.clear(),
                other => return Err(format!("unexpected scan case: {other}")),
            }
            world.baseline = world.snapshot();
            let changed = world.scan()?;
            if args[0] == "a classified review" {
                ensure(changed && !world.scan()?, "the sweep must recover the review once")
            } else {
                ensure(!changed, "the sweep must leave ineligible records alone")
            }
        })
        .when("the same deciding action is repeated with {}", |world, args| {
            world.live(false)?;
            world.first = Some(world.receipt()?.clone());
            match args[0].as_str() {
                "its original proof" => {}
                "a corrupt saved action" => lock_db(world.db()).actions.values_mut().find(|row| row["intent"]["policy"] == SUPERSEDING_POLICY)
                    .unwrap()["intent"]["target_sha256"] = json!("f".repeat(64)),
                other => return Err(format!("unexpected replay case: {other}")),
            }
            world.baseline = world.snapshot();
            world.live(false)
        })
        .then("a fresh independent review queues for the same source without approval", |world, _| queued(world))
        .then("the new review spends the allowance associated with the root review", |world, _| {
            queued(world)?;
            let state = lock_db(world.db());
            ensure(world.receipt()?["review_generation"] == 2
                && state.retry_events.values().next().unwrap()["phase_id"] == format!("reviewer_correction.{ROOT_REVIEW}"),
                "successive review replacements must use a common correction allowance")
        })
        .then("the workflow escalates without queuing another replacement", |world, _| {
            let state = lock_db(world.db());
            ensure(world.receipt()?["reason"] == "reviewer_protocol_exhausted"
                && state.workflows[&native_workflow_id().to_string()]["phase"] == "escalated"
                && state.workflow_reviews.len() == 1 && state.job_notifications == 0
                && state.retry_events[&RETRY_EVENT.to_string()]["used"] == 20,
                "the exhausted event must retain its existing spend")
        })
        .then("the same replacement receipt returns without a duplicate", |world, _| {
            ensure(Some(world.receipt()?) == world.first.as_ref() && world.snapshot() == world.baseline,
                "exact replay must preserve previously committed recovery")
        })
        .then("the workflow is preserved without replacement", |world, _| {
            ensure(world.snapshot() == world.baseline, "the scan must have no persistent effects")
        })
        .then("replacement is rejected with code {} without effects", |world, args| {
            ensure(world.result.as_ref() == Some(&Err(WorkError::rejected(409, &args[0]))),
                format!("expected {}, got {:?}", args[0], world.result))?;
            ensure(world.snapshot() == world.baseline, "the rejected replacement must have no persistent effects")
        });
    let report = verify(
        include_str!("../../features/saga_superseding_review.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 19);
}
