use super::{
    digest_of, impl_task_id, native_matcher, plan_task_id, workflow_id, ResolvingCatalog,
    World as ReviewRounds,
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_error::WorkError;
use forge_work::workflow::PEER_WIRE_ERROR;
use forge_work::workflow_policy::ProjectWorkflowPolicy;
use serde_json::{json, Value};
use uuid::Uuid;

use super::saga_harness::{lock_db, shared_db, SagaDb};

const PROJECT: &str = "homelab";
const SOURCE_REVISION: i64 = 3;

fn repair_policy() -> Value {
    json!({
        "max_rounds": 3,
        "max_stagnant_rounds": 2,
        "max_infrastructure_retries": 1,
    })
}

struct StoppedReview {
    id: Uuid,
    local_id: String,
    critic: Uuid,
    critic_attempt: Uuid,
    critic_receipt: Uuid,
    decide: Uuid,
    target_sha: String,
    result_sha: String,
}

impl StoppedReview {
    fn new(rounds: &mut ReviewRounds, transcription_defect: bool) -> Result<Self, String> {
        rounds.db = Some(shared_db());
        rounds.seed_workflow();
        let db = rounds.db();
        let snapshot = ProjectWorkflowPolicy::new("agy-author", "codex-reviewer", 3, false)
            .unwrap()
            .snapshot(
                &ResolvingCatalog {
                    profiles: Vec::new(),
                },
                &repair_policy(),
                &native_matcher,
            )
            .map_err(|error| error.to_string())?;
        {
            let mut db = lock_db(&db);
            let workflow = db.workflows.get_mut(&workflow_id().to_string()).unwrap();
            workflow["policy_digest"] = snapshot["policy_digest"].clone();
            workflow["snapshot"] = snapshot.clone();
            for (task_id, key) in [
                (impl_task_id(), "author_implement"),
                (plan_task_id(), "author_plan"),
            ] {
                let recipe = PinnedRecipe::from_snapshot(&snapshot, key, &native_matcher)?;
                let task = db.tasks.get_mut(&task_id.to_string()).unwrap();
                task["pinned_recipe"] = recipe.to_dict();
                task["recipe_digest"] = json!(recipe.digest);
            }
        }
        let store = rounds.store_with_repair_policy(repair_policy());
        rounds.admit_reviewer_with(&store)?;

        let id = rounds.workflow_review.unwrap();
        let critic = rounds.reviewer_task.unwrap();
        let mut db = lock_db(&db);
        let review = db.workflow_reviews.get_mut(&id.to_string()).unwrap();
        let local_id = review["source_review_id"].as_str().unwrap().to_owned();
        let target_sha = review["target_sha256"].as_str().unwrap().to_owned();
        let target: Value = serde_json::from_str(review["target_json"].as_str().unwrap())
            .map_err(|error| error.to_string())?;
        let context_sha = if transcription_defect {
            "f".repeat(64)
        } else {
            target_sha.clone()
        };
        let verdict = json!({
            "version": 1,
            "workflow_id": target["workflow_id"],
            "workflow_review_id": target["workflow_review_id"],
            "target_kind": target["target_kind"],
            "source_task_id": target["source_task_id"],
            "source_attempt_id": target["source_attempt_id"],
            "source_result_sha256": target["source_result_sha256"],
            "source_revision": target["source_revision"],
            "context_sha256": context_sha,
            "decision": "approve",
            "summary": "The source matches the reviewed candidate.",
            "findings": [],
            "attested_finding_ids": [],
        });
        let content = verdict.to_string();
        let result_sha = digest_of(&content);
        let critic_attempt = Uuid::new_v4();
        let critic_receipt = Uuid::new_v4();
        let decide = Uuid::new_v4();
        review["status"] = json!("escalated");
        review["owner_id"] = json!("owner");
        review["project_alias"] = json!(PROJECT);
        review["reviewer_attempt_id"] = json!(critic_attempt.to_string());
        review["reviewer_result_sha256"] = json!(result_sha);
        review["verdict_json"] = json!(content);
        review["verdict_sha256"] = json!(result_sha);
        review["review_generation"] = json!(0);
        review["supersedes_workflow_review_id"] = Value::Null;
        let local = db.reviews.get_mut(&local_id).unwrap();
        local["owner_id"] = json!("owner");
        local["project_alias"] = json!(PROJECT);
        local["round"] = json!(1);
        let author_attempt = target["source_attempt_id"].as_str().unwrap().to_string();
        let author_receipt = Uuid::new_v4();
        let workflow = db.workflows.get_mut(&workflow_id().to_string()).unwrap();
        workflow["phase"] = json!("escalated");
        workflow["enabled"] = json!(false);
        workflow["escalation_reason"] = json!(PEER_WIRE_ERROR);

        let reviewer_task = db.tasks.get_mut(&critic.to_string()).unwrap();
        reviewer_task["status"] = json!("awaiting_review");
        reviewer_task["latest_attempt_id"] = json!(critic_attempt.to_string());
        db.attempts.insert(
            critic_attempt.to_string(),
            json!({
                "id": critic_attempt.to_string(), "attempt_id": critic_attempt.to_string(),
                "task_id": critic.to_string(), "content": content, "result_sha256": result_sha,
            }),
        );
        for (task_id, attempt_id, receipt_id) in [
            (impl_task_id(), author_attempt, author_receipt),
            (critic, critic_attempt.to_string(), critic_receipt),
        ] {
            let task = db.tasks[&task_id.to_string()].clone();
            let unit = format!("forge-review-{attempt_id}.service");
            let attempt = db.attempts.get_mut(&attempt_id).unwrap();
            attempt["phase"] = json!("stopped");
            attempt["reservation_active"] = json!(false);
            attempt["lease_expires_at"] = Value::Null;
            attempt["published_at"] = json!("2026-11-27T03:00:00+00:00");
            attempt["pinned_recipe"] = task["pinned_recipe"].clone();
            attempt["recipe_digest"] = task["recipe_digest"].clone();
            attempt["unit_name"] = json!(unit);
            db.receipts.insert(
                receipt_id.to_string(),
                json!({
                    "id": receipt_id.to_string(), "task_id": task_id.to_string(),
                    "attempt_id": attempt_id, "task_revision": task["revision"],
                    "stop_proof": {"source": "systemd", "scope_stopped": true, "unit_name": unit},
                }),
            );
        }
        db.actions.insert(
            decide.to_string(),
            json!({
                "action_id": decide.to_string(), "workflow_id": workflow_id().to_string(),
                "workflow_review_id": id.to_string(), "project_alias": PROJECT,
                "kind": "decide", "source_key": format!("{critic_attempt}:{result_sha}"),
                "status": "handoff", "finish_receipt": null, "intent": null,
                "worker_id": "previous-worker", "lease_token": Uuid::new_v4().to_string(),
                "lease_expires_at": "2026-11-27T02:00:00+00:00",
            }),
        );
        db.readiness = vec![json!({"projects": [PROJECT], "profiles": [
            {"alias": "agy-author", "backend": "antigravity", "model": "gemini-primary", "modes": ["implement"]},
            {"alias": "codex-reviewer", "backend": "antigravity", "model": "gemini-primary", "modes": ["review"]},
        ]})];
        Ok(Self {
            id,
            local_id,
            critic,
            critic_attempt,
            critic_receipt,
            decide,
            target_sha,
            result_sha,
        })
    }

    fn candidate(&self) -> Value {
        json!({
            "project_alias": PROJECT, "workflow_review_id": self.id.to_string(),
            "source_revision": SOURCE_REVISION, "attempt_id": self.critic_attempt.to_string(),
            "result_sha256": self.result_sha, "target_sha256": self.target_sha,
        })
    }
}

#[derive(Default)]
struct World {
    rounds: ReviewRounds,
    stopped: Option<StoppedReview>,
    before: Option<SagaDb>,
    result: Option<Result<Value, WorkError>>,
    repeated: Option<Result<Value, WorkError>>,
}

impl World {
    fn seed(&mut self, transcription_defect: bool) -> Result<(), String> {
        self.stopped = Some(StoppedReview::new(&mut self.rounds, transcription_defect)?);
        Ok(())
    }

    fn stopped(&self) -> &StoppedReview {
        self.stopped.as_ref().unwrap()
    }

    fn before(&self) -> &SagaDb {
        self.before.as_ref().unwrap()
    }

    fn snapshot(&mut self) {
        self.before = Some(lock_db(&self.rounds.db()).clone());
    }

    fn retry(&self, revision: i64, key: &str) -> Result<Value, WorkError> {
        let stopped = self.stopped();
        self.rounds
            .store_with_repair_policy(repair_policy())
            .retry_peer_verdict(
                PROJECT,
                stopped.id,
                revision,
                stopped.critic_attempt,
                &stopped.result_sha,
                &stopped.target_sha,
                key,
            )
    }

    fn recover(&self) -> Result<(), WorkError> {
        self.rounds
            .store_with_repair_policy(repair_policy())
            .recover_peer_verdicts()
    }

    fn assert_unchanged(&self) -> Result<(), String> {
        let db = self.rounds.db();
        let db = lock_db(&db);
        let before = self.before();
        ensure(
            db.workflows == before.workflows
                && db.workflow_reviews == before.workflow_reviews
                && db.reviews == before.reviews
                && db.tasks == before.tasks
                && db.attempts == before.attempts
                && db.receipts == before.receipts
                && db.actions == before.actions
                && db.events == before.events
                && db.budgets == before.budgets
                && db.job_notifications == before.job_notifications,
            "refused recovery must leave all rows and notifications unchanged",
        )
    }
}

impl World {
    fn alter_and_retry(&mut self, condition: &str) -> Result<(), String> {
        let stopped = self.stopped();
        let binding = stopped.id.to_string();
        let mut revision = SOURCE_REVISION;
        let mut key = "recover-peer";
        let db = self.rounds.db();
        {
            let mut db = lock_db(&db);
            match condition {
                "a malformed key" => key = "invalid key",
                "a stale revision" => revision -= 1,
                "a missing stop receipt" => {
                    db.receipts.remove(&stopped.critic_receipt.to_string());
                }
                "a different source plan" => {
                    db.tasks.get_mut(&impl_task_id().to_string()).unwrap()["plan_decision_id"] =
                        json!(Uuid::new_v4().to_string());
                }
                "unconfirmed cleanup" => {
                    db.reviews.get_mut(&stopped.local_id).unwrap()["verification"]
                        ["cleanup_confirmed"] = json!(false);
                }
                "an unrelated decide action" => {
                    db.actions.get_mut(&stopped.decide.to_string()).unwrap()
                        ["workflow_review_id"] = json!(Uuid::new_v4().to_string());
                }
                "a spent replay allowance" => {
                    db.actions.insert(Uuid::new_v4().to_string(), json!({
                        "workflow_id": workflow_id().to_string(), "kind": "decide",
                        "source_key": "peer-verdict-replay:historical-review", "status": "completed",
                    }));
                }
                "an exhausted code budget" => {
                    db.budgets.insert(
                        impl_task_id().to_string(),
                        json!({
                            "repair_rounds": 3, "stagnant_rounds": 0,
                            "policy": {"max_stagnant_rounds": 2},
                        }),
                    );
                }
                "a live workflow action" => {
                    db.actions.insert(Uuid::new_v4().to_string(), json!({
                        "workflow_id": workflow_id().to_string(), "kind": "merge", "status": "leased",
                    }));
                }
                "an unavailable reviewer" => {
                    db.readiness[0]["profiles"].as_array_mut().unwrap().pop();
                }
                "an already superseding review" => {
                    let review = db.workflow_reviews.get_mut(&binding).unwrap();
                    review["supersedes_workflow_review_id"] = json!(Uuid::new_v4().to_string());
                    review["review_generation"] = json!(1);
                }
                _ => return Err(format!("unrecognized fixture condition: {condition}")),
            }
        }
        self.snapshot();
        self.result = Some(self.retry(revision, key));
        Ok(())
    }

    fn assert_replayed(&self) -> Result<(), String> {
        let stopped = self.stopped();
        let before = self.before();
        let db = self.rounds.db();
        let db = lock_db(&db);
        let receipt = self
            .result
            .as_ref()
            .unwrap()
            .as_ref()
            .map_err(ToString::to_string)?;
        assert_eq!(
            receipt,
            self.repeated
                .as_ref()
                .unwrap()
                .as_ref()
                .map_err(ToString::to_string)?
        );
        assert_eq!(
            receipt,
            &json!({
                "status": "peer_verdict_replay_queued", "workflow_id": workflow_id().to_string(),
                "workflow_review_id": stopped.id.to_string(), "source_task_id": impl_task_id().to_string(),
                "reviewer_attempt_id": stopped.critic_attempt.to_string(),
                "reviewer_result_sha256": stopped.result_sha, "target_sha256": stopped.target_sha,
                "action_id": stopped.decide.to_string(),
            })
        );
        let id = workflow_id().to_string();
        assert_eq!(db.workflows[&id]["phase"], "code_review");
        assert_eq!(db.workflows[&id]["enabled"], true);
        assert_eq!(db.workflows[&id]["escalation_reason"], "");
        let action = &db.actions[&stopped.decide.to_string()];
        assert_eq!(action["status"], "pending");
        for key in ["worker_id", "lease_token", "lease_expires_at"] {
            assert!(action.get(key).is_some_and(Value::is_null), "{key}");
        }
        let review_id = stopped.id.to_string();
        let mut unchanged_review = db.workflow_reviews[&review_id].clone();
        assert_eq!(unchanged_review["status"], "reviewing");
        unchanged_review["status"] = json!("escalated");
        assert_eq!(unchanged_review, before.workflow_reviews[&review_id]);
        assert_eq!(db.tasks, before.tasks);
        assert_eq!(db.attempts, before.attempts);
        assert_eq!(db.reviews, before.reviews);
        assert_eq!(db.events, before.events);
        assert_eq!(db.job_notifications, before.job_notifications + 1);
        assert_eq!(db.actions.len(), before.actions.len() + 1);
        let saved = db
            .actions
            .values()
            .find(|action| {
                action["source_key"]
                    == format!(
                        "peer-verdict-replay:{}:{}",
                        stopped.id, stopped.critic_attempt
                    )
            })
            .expect("saved recovery action");
        assert_eq!(saved["status"], "completed");
        assert_eq!(saved["intent"]["max_replays"], 1);
        assert_eq!(saved["finish_receipt"]["receipt"], *receipt);
        Ok(())
    }

    fn assert_corrected(&self) -> Result<(), String> {
        let stopped = self.stopped();
        let before = self.before();
        let db = self.rounds.db();
        let db = lock_db(&db);
        let receipt = self
            .result
            .as_ref()
            .unwrap()
            .as_ref()
            .map_err(ToString::to_string)?;
        assert_eq!(
            receipt,
            self.repeated
                .as_ref()
                .unwrap()
                .as_ref()
                .map_err(ToString::to_string)?
        );
        assert_eq!(receipt["status"], "peer_verdict_correction_queued");
        assert_eq!(
            receipt["defect"],
            json!({
                "check": "verdict.identity.context_sha256", "reason": "context_digest_transcription",
                "expected_length": 64, "actual_length": 64, "actual_is_lowercase_hex": true,
            })
        );
        assert_eq!(receipt["target_sha256"], stopped.target_sha);
        assert_eq!(receipt["reviewer_result_sha256"], stopped.result_sha);
        let id = workflow_id().to_string();
        assert_eq!(db.workflows[&id]["phase"], "code_review");
        assert_eq!(db.workflows[&id]["enabled"], true);
        let original_id = stopped.id.to_string();
        let mut original = db.workflow_reviews[&original_id].clone();
        assert_eq!(original["status"], "superseded");
        original["status"] = json!("escalated");
        assert_eq!(original, before.workflow_reviews[&original_id]);
        assert_eq!(db.workflow_reviews.len(), before.workflow_reviews.len() + 1);
        let successor_id = receipt["superseding_workflow_review_id"].as_str().unwrap();
        let successor = &db.workflow_reviews[successor_id];
        assert_eq!(successor["status"], "reviewing");
        assert_eq!(successor["review_generation"], 1);
        assert_eq!(successor["supersedes_workflow_review_id"], original_id);
        assert_eq!(successor["source_revision"], original["source_revision"]);
        assert_eq!(
            successor["source_result_sha256"],
            original["source_result_sha256"]
        );
        assert_ne!(successor["target_sha256"], original["target_sha256"]);
        assert_eq!(successor["reviewer_task_id"], receipt["reviewer_task_id"]);
        let queued_id = receipt["reviewer_task_id"].as_str().unwrap();
        let queued = &db.tasks[queued_id];
        assert_eq!(queued["status"], "queued");
        assert_eq!(queued["mode"], "review");
        assert_eq!(queued["review_target_sha256"], successor["target_sha256"]);
        assert_eq!(db.tasks[&stopped.critic.to_string()]["status"], "completed");
        assert_eq!(
            db.tasks[&impl_task_id().to_string()],
            before.tasks[&impl_task_id().to_string()]
        );
        assert_eq!(db.attempts, before.attempts);
        assert_eq!(db.reviews, before.reviews);
        assert_eq!(db.budgets, before.budgets);
        assert_eq!(
            db.actions[&stopped.decide.to_string()],
            before.actions[&stopped.decide.to_string()]
        );
        assert_eq!(db.actions.len(), before.actions.len() + 2);
        let key = format!("peer-correction-{}:1", stopped.id);
        let saved = db
            .actions
            .values()
            .find(|row| row["source_key"] == key)
            .unwrap();
        assert_eq!(saved["finish_receipt"]["receipt"], *receipt);
        assert_eq!(db.event_kinds(stopped.critic), ["queued", "completed"]);
        assert_eq!(
            db.event_kinds(Uuid::parse_str(queued_id).unwrap()),
            ["queued"]
        );
        assert_eq!(db.job_notifications, before.job_notifications + 2);
        Ok(())
    }
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "Forge can inspect a stopped peer verdict and its immutable source",
            |w: &mut World, _| w.seed(false),
        )
        .given(
            "Forge can inspect a stopped verdict with a context digest transcription defect",
            |w: &mut World, _| w.seed(true),
        )
        .when("the same recovery request arrives twice", |w, _| {
            w.snapshot();
            w.result = Some(w.retry(SOURCE_REVISION, "recover-peer"));
            w.repeated = Some(w.retry(SOURCE_REVISION, "recover-peer"));
            Ok(())
        })
        .when("a repeated recovery changes the idempotency key", |w, _| {
            w.retry(SOURCE_REVISION, "recover-peer")
                .map_err(|e| e.to_string())?;
            w.snapshot();
            w.result = Some(w.retry(SOURCE_REVISION, "different-key"));
            Ok(())
        })
        .when(
            "a saved recovery receipt loses its completion evidence",
            |w, _| {
                w.retry(SOURCE_REVISION, "recover-peer")
                    .map_err(|e| e.to_string())?;
                {
                    let db = w.rounds.db();
                    let mut db = lock_db(&db);
                    let replay = db
                        .actions
                        .values_mut()
                        .find(|row| {
                            row["source_key"]
                                .as_str()
                                .is_some_and(|key| key.starts_with("peer-verdict-replay:"))
                        })
                        .unwrap();
                    replay["finish_receipt"] = Value::Null;
                }
                w.snapshot();
                w.result = Some(w.retry(SOURCE_REVISION, "recover-peer"));
                Ok(())
            },
        )
        .when("recovery encounters {}", |w, args| {
            w.alter_and_retry(&args[0])
        })
        .when(
            "the recovery scan sees a refused candidate before an eligible one",
            |w, _| {
                let candidate = w.stopped().candidate();
                let mut refused = candidate.clone();
                refused["target_sha256"] = json!("not-a-digest");
                lock_db(&w.rounds.db()).peer_verdict_scan = vec![refused, candidate];
                w.snapshot();
                w.recover().map_err(|e| e.to_string())?;
                let scan_key = format!("peer-wire-{}", w.stopped().id);
                w.result = Some(w.retry(SOURCE_REVISION, &scan_key));
                w.repeated = Some(w.retry(SOURCE_REVISION, &scan_key));
                Ok(())
            },
        )
        .when(
            "a scanned workflow has an unreadable pinned recipe",
            |w, _| {
                let candidate = w.stopped().candidate();
                {
                    let db = w.rounds.db();
                    let mut db = lock_db(&db);
                    db.workflows.get_mut(&workflow_id().to_string()).unwrap()["snapshot"]
                        ["recipes"] = json!({});
                    db.peer_verdict_scan = vec![candidate];
                }
                w.snapshot();
                w.result = Some(w.recover().map(|()| Value::Null));
                Ok(())
            },
        )
        .then(
            "the original action is available with a single recovery receipt",
            |w, _| w.assert_replayed(),
        )
        .then(
            "a fresh reviewer is queued and the original verdict remains historical",
            |w, _| w.assert_corrected(),
        )
        .then("the recovery is rejected with {} and {}", |w, args| {
            let status = args[0].parse::<u16>().unwrap();
            assert_eq!(
                w.result.as_ref().unwrap().as_ref().unwrap_err(),
                &WorkError::rejected(status, args[1].clone())
            );
            Ok(())
        })
        .then(
            "the scan reports the missing recipe as a store failure",
            |w, _| {
                assert_eq!(
                    w.result.as_ref().unwrap().as_ref().unwrap_err(),
                    &WorkError::store("Missing snapshot recipe")
                );
                Ok(())
            },
        )
        .then(
            "the workflow rows and notification count are unchanged",
            |w, _| w.assert_unchanged(),
        )
}

#[test]
fn peer_verdict_ingress_feature() {
    let report = verify(
        include_str!("../../features/saga_peer_verdict.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_peer_verdict.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 18);
}
