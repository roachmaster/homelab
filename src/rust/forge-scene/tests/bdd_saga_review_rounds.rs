//! Bindings for features/saga_review_rounds.feature: the
//! coordinator's claim + process loop over the shared saga
//! store (tests/saga_harness.rs) — admit_reviewer builds the
//! immutable target, the reviewer's strict verdict drives
//! apply_verdict, and the Review transition opens the repair
//! round or advances the workflow to publishing.

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::sha256_canonical;

/// The target validator binds source_result_sha256 to the
/// real SHA-256 of the artifact bytes, so fixture digests
/// are the genuine article.
fn digest_of(content: &str) -> String {
    forge_work::canonical::sha256_hex(content.as_bytes())
}
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_error::WorkError;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{CoordinatorConfig, WorkflowDecisionPort, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use serde_json::{json, Value};
use uuid::Uuid;

#[path = "saga_harness.rs"]
mod saga_harness;
use saga_harness::{shared_db, SharedDb};

#[path = "saga_peer_verdict/cases.rs"]
mod peer_verdict_ingress;

fn native_matcher(_: Option<&str>, _: Option<&str>, _: Option<&str>) -> bool {
    true
}

fn agy_recipe(mode: &str, model: &str) -> Value {
    json!({
        "version": 2,
        "backend": "antigravity",
        "model": model,
        "resource_profile": "forge-coding-v10",
        "mode": mode,
        "generation_token_limit": null,
        "policy_digest": "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523",
    })
}

fn snapshot() -> Value {
    let mut snapshot = json!({
        "author_profile": "agy-author",
        "reviewer_profile": "codex-reviewer",
        "recipes": {
            "author_plan": {"recipe": agy_recipe("plan", "gemini-primary"), "digest": "d-plan"},
            "author_implement": {"recipe": agy_recipe("implement", "gemini-primary"), "digest": "d-impl"},
            "reviewer_review": {"recipe": agy_recipe("review", "gemini-primary"), "digest": "d-rev"},
        },
    });
    let digest = sha256_canonical(&snapshot);
    snapshot["policy_digest"] = json!(digest);
    snapshot
}

struct ResolvingCatalog {
    profiles: Vec<(String, CatalogProfile)>,
}

impl WorkflowCatalog for ResolvingCatalog {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        self.profiles
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, profile)| profile.clone())
    }

    fn resolve(
        &self,
        _alias: &str,
        mode: &str,
        matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = agy_recipe(mode, "gemini-primary");
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, matcher).ok()
    }

    fn resolve_backup(
        &self,
        _alias: &str,
        mode: &str,
        model: &str,
        matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<PinnedRecipe> {
        let recipe = agy_recipe(mode, model);
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, matcher).ok()
    }

    fn resolve_handoff(
        &self,
        alias: &str,
        mode: &str,
        matcher: &dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool,
    ) -> Option<(String, PinnedRecipe)> {
        let recipe = agy_recipe(mode, "gemini-primary");
        let digest = sha256_canonical(&recipe);
        PinnedRecipe::parse(&recipe, &digest, matcher)
            .ok()
            .map(|pinned| (alias.to_string(), pinned))
    }
}

struct SagaDecisions;

impl WorkflowDecisionPort for SagaDecisions {
    fn plan_decide(&self, _request: &PlanDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide(&self, _request: &ReviewDecideRequest) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume(&self, request: &ResumeRequest) -> Result<Value, WorkError> {
        Ok(json!({"status": "resumed", "task_id": request.task_id.to_string()}))
    }
    fn resume_corrected(
        &self,
        _request: &ResumeRequest,
        _authority: &forge_work::reviewer_correction::BoundReviewerCorrectionAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_native_retry(
        &self,
        _request: &ResumeRequest,
        _authority: &forge_work::workflow_ingress::BoundNativeRetryAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn resume_plan_lineage(
        &self,
        _request: &ResumeRequest,
        _authority: &forge_work::plan_lineage::BoundPlanLineageAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_preparation(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &forge_work::workflow_ingress::BoundPreparationRetryAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_owner(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &forge_work::owner_reverification::BoundOwnerVerificationAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn review_decide_postfix(
        &self,
        _request: &ReviewDecideRequest,
        _authority: &forge_work::native_ci_postfix::BoundPostfixVerificationAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn handoff_author(
        &self,
        _command: &forge_work::operator_dtos::AuthorHandoff,
        _target_profile: &str,
        _recipe: &PinnedRecipe,
        _workspace_digest: Option<&str>,
        _authority: &forge_work::agent_handoff::BoundAuthorHandoffAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
}

fn workflow_id() -> Uuid {
    Uuid::from_u128(601)
}
fn plan_task_id() -> Uuid {
    Uuid::from_u128(602)
}
fn plan_attempt_id() -> Uuid {
    Uuid::from_u128(603)
}
fn decision_id() -> Uuid {
    Uuid::from_u128(604)
}
fn impl_task_id() -> Uuid {
    Uuid::from_u128(605)
}

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    round: u32,
    source_task: Option<Uuid>,
    workflow_review: Option<Uuid>,
    reviewer_task: Option<Uuid>,
    identical_retry: bool,
    first_candidate: String,
    repair_snapshot: Option<(bool, String)>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("the saga store is seeded")
    }

    fn store(&self) -> WorkflowStore {
        self.store_with_repair_policy(json!({}))
    }

    fn store_with_repair_policy(&self, repair_policy: Value) -> WorkflowStore {
        let profile = |model: &str| CatalogProfile {
            execution_enabled: true,
            backend: "antigravity".to_string(),
            model: model.to_string(),
            backup_models: Vec::new(),
            quota_handoff_profile: None,
        };
        let profiles = vec![
            ("agy-author".to_string(), profile("gemini-primary")),
            ("codex-reviewer".to_string(), profile("gemini-primary")),
        ];
        let config = CoordinatorConfig {
            owner: "owner".to_string(),
            allowed_projects: vec!["homelab".to_string()],
            allowed_modes: vec![
                "plan".to_string(),
                "review".to_string(),
                "implement".to_string(),
            ],
            max_pending: 8,
            profiles: profiles.clone(),
            project_workflows: vec![(
                "homelab".to_string(),
                ProjectWorkflowPolicy::new("agy-author", "codex-reviewer", 3, false)
                    .expect("the project policy is valid"),
            )],
            repair_policy,
            workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
        };
        WorkflowStore::new(
            config,
            Box::new(ResolvingCatalog { profiles }),
            Box::new(saga_harness::SagaTxFactory { db: self.db() }),
            Box::new(SagaDecisions),
            Box::new(native_matcher),
            false,
        )
    }

    /// Seed one review round for `source` whose latest attempt
    /// produced `candidate`.
    fn seed_round(&mut self, source: Uuid, candidate: &str, revision: i64) {
        self.round += 1;
        let attempt = Uuid::new_v4();
        let local_review = Uuid::new_v4();
        let workflow_review = Uuid::new_v4();
        let action = Uuid::new_v4();
        self.workflow_review = Some(workflow_review);
        let sha = digest_of(candidate);
        let commit = format!("{:040x}", self.round);
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.attempts.insert(
            attempt.to_string(),
            json!({
                "id": attempt.to_string(),
                "attempt_id": attempt.to_string(),
                "task_id": source.to_string(),
                "phase": "finished",
                "content": candidate,
                "result_sha256": sha,
            }),
        );
        if let Some(task) = db.tasks.get_mut(&source.to_string()) {
            task["status"] = json!("awaiting_review");
            task["latest_attempt_id"] = json!(attempt.to_string());
        }
        db.reviews.insert(
            local_review.to_string(),
            json!({
                "id": local_review.to_string(),
                "task_id": source.to_string(),
                "attempt_id": attempt.to_string(),
                "plan_decision_id": decision_id().to_string(),
                "scope_plan_decision_id": decision_id().to_string(),
                "candidate_commit": commit,
                "gate_manifest_sha256": "a".repeat(64),
                "status": "awaiting_review",
                "verification": {
                    "checks_passed": true,
                    "cleanup_confirmed": true,
                    "checks": [{
                        "check_id": "fmt",
                        "status": "passed",
                        "head_sha": commit,
                    }],
                    "integration_base": "b".repeat(40),
                    "candidate_workspace_digest": "d".repeat(64),
                    "toolchain": "rust",
                },
                "verified_finding_ids": [],
                "findings": [],
                "stagnant_rounds": 0,
            }),
        );
        db.workflow_reviews.insert(
            workflow_review.to_string(),
            json!({
                "id": workflow_review.to_string(),
                "workflow_review_id": workflow_review.to_string(),
                "workflow_id": workflow_id().to_string(),
                "source_task_id": source.to_string(),
                "source_attempt_id": attempt.to_string(),
                "source_revision": revision,
                "source_result_sha256": sha,
                "target_kind": "code",
                "source_review_id": local_review.to_string(),
                "candidate_commit": commit,
                "gate_manifest_sha256": "a".repeat(64),
                "status": "pending",
            }),
        );
        db.actions.insert(
            action.to_string(),
            json!({
                "id": action.to_string(),
                "action_id": action.to_string(),
                "workflow_id": workflow_id().to_string(),
                "workflow_review_id": workflow_review.to_string(),
                "project_alias": "homelab",
                "kind": "review",
                "status": "pending",
            }),
        );
    }

    fn seed_workflow(&mut self) {
        let snapshot = snapshot();
        let plan_recipe =
            PinnedRecipe::from_snapshot(&snapshot, "author_plan", &native_matcher).expect("plan");
        let impl_recipe =
            PinnedRecipe::from_snapshot(&snapshot, "author_implement", &native_matcher)
                .expect("implement");
        let db = self.db();
        let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows.insert(
            workflow_id().to_string(),
            json!({
                "id": workflow_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "owner_id": "owner",
                "project_alias": "homelab",
                "root_task_id": plan_task_id().to_string(),
                "phase": "implement",
                "enabled": true,
                "escalation_reason": "",
                "plan_revisions": 0,
                "policy_digest": snapshot["policy_digest"],
                "snapshot": snapshot,
            }),
        );
        db.tasks.insert(
            plan_task_id().to_string(),
            json!({
                "id": plan_task_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "root_task_id": plan_task_id().to_string(),
                "project_alias": "homelab",
                "mode": "plan",
                "status": "completed",
                "revision": 4,
                "latest_attempt_id": plan_attempt_id().to_string(),
                "agent_profile": "agy-author",
                "pinned_recipe": plan_recipe.to_dict(),
                "recipe_digest": plan_recipe.digest,
                "prompt": "Plan the saga work.",
                "title": "Saga work",
                "acceptance_criteria": "The plan covers the saga.",
                "base_revision": "base-1",
                "created_at": "2026-11-27T00:00:00+00:00",
                "workflow_required": true,
            }),
        );
        db.attempts.insert(
            plan_attempt_id().to_string(),
            json!({
                "id": plan_attempt_id().to_string(),
                "attempt_id": plan_attempt_id().to_string(),
                "task_id": plan_task_id().to_string(),
                "phase": "finished",
                "content": "The approved plan document.",
                "result_sha256": digest_of("The approved plan document."),
            }),
        );
        db.plan_decisions.insert(
            decision_id().to_string(),
            json!({
                "id": decision_id().to_string(),
                "decision_id": decision_id().to_string(),
                "task_id": plan_task_id().to_string(),
                "decision": "resume",
                "plan_attempt_id": plan_attempt_id().to_string(),
                "plan_sha256": digest_of("The approved plan document."),
            }),
        );
        db.tasks.insert(
            impl_task_id().to_string(),
            json!({
                "id": impl_task_id().to_string(),
                "workflow_id": workflow_id().to_string(),
                "root_task_id": plan_task_id().to_string(),
                "parent_task_id": plan_task_id().to_string(),
                "project_alias": "homelab",
                "mode": "implement",
                "status": "running",
                "revision": 3,
                "plan_decision_id": decision_id().to_string(),
                "scope_plan_decision_id": decision_id().to_string(),
                "agent_profile": "agy-author",
                "pinned_recipe": impl_recipe.to_dict(),
                "recipe_digest": impl_recipe.digest,
                "prompt": "Implement the approved plan.",
                "title": "Saga work",
                "acceptance_criteria": "The plan is implemented.",
                "base_revision": "base-1",
                "created_at": "2026-11-27T00:00:00+00:00",
                "workflow_required": true,
            }),
        );
        drop(db);
        self.source_task = Some(impl_task_id());
        self.first_candidate = "candidate v1: the initial implementation".to_string();
        let candidate = self.first_candidate.clone();
        self.seed_round(impl_task_id(), &candidate, 3);
    }

    /// claim + process once (admits the reviewer for the
    /// pending review action).
    fn admit_reviewer(&mut self) -> Result<(), String> {
        self.admit_reviewer_with(&self.store())
    }

    fn admit_reviewer_with(&mut self, store: &WorkflowStore) -> Result<(), String> {
        let job = store
            .claim("saga-coordinator")
            .map_err(|e| e.to_string())?
            .ok_or("no action was claimed")?;
        store.process(&job).map_err(|e| e.to_string())?;
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        let wfr = self.workflow_review.expect("round seeded").to_string();
        self.reviewer_task = db
            .tasks
            .values()
            .find(|row| row["mode"] == json!("review") && row["workflow_review_id"] == json!(wfr))
            .map(|row| Uuid::parse_str(row["id"].as_str().unwrap_or("")).unwrap_or_default());
        if self.reviewer_task.is_none() {
            return Err("the reviewer was not admitted".to_string());
        }
        Ok(())
    }

    /// The reviewer finishes with `decision`; claim + process
    /// applies the verdict.
    fn apply_verdict(&mut self, decision: &str, findings: Value) -> Result<(), String> {
        let reviewer = self.reviewer_task.expect("reviewer admitted");
        let wfr = self.workflow_review.expect("round seeded");
        let (target_raw, target_sha, source, attempt) = {
            let db = self.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let review = &db.workflow_reviews[&wfr.to_string()];
            (
                review["target_json"].as_str().unwrap_or("").to_string(),
                review["target_sha256"].as_str().unwrap_or("").to_string(),
                Uuid::parse_str(review["source_task_id"].as_str().unwrap_or(""))
                    .unwrap_or_default(),
                Uuid::parse_str(review["source_attempt_id"].as_str().unwrap_or(""))
                    .unwrap_or_default(),
            )
        };
        let target: Value = serde_json::from_str(&target_raw).map_err(|e| e.to_string())?;
        let verdict = json!({
            "version": 1,
            "workflow_id": workflow_id().to_string(),
            "workflow_review_id": wfr.to_string(),
            "target_kind": "code",
            "source_task_id": source.to_string(),
            "source_attempt_id": attempt.to_string(),
            "source_result_sha256": target["source_result_sha256"],
            "source_revision": target["source_revision"],
            "context_sha256": target_sha,
            "decision": decision,
            "summary": format!("Verdict: {decision}."),
            "findings": findings,
            "attested_finding_ids": [],
        });
        let verdict_raw = serde_json::to_string(&verdict).map_err(|e| e.to_string())?;
        let reviewer_attempt = Uuid::new_v4();
        let action = Uuid::new_v4();
        {
            let db = self.db();
            let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
            db.attempts.insert(
                reviewer_attempt.to_string(),
                json!({
                    "id": reviewer_attempt.to_string(),
                    "attempt_id": reviewer_attempt.to_string(),
                    "task_id": reviewer.to_string(),
                    "phase": "finished",
                    "content": verdict_raw,
                    "result_sha256": digest_of(&verdict_raw),
                }),
            );
            if let Some(task) = db.tasks.get_mut(&reviewer.to_string()) {
                task["status"] = json!("awaiting_review");
                task["latest_attempt_id"] = json!(reviewer_attempt.to_string());
            }
            db.actions.insert(
                action.to_string(),
                json!({
                    "id": action.to_string(),
                    "action_id": action.to_string(),
                    "workflow_id": workflow_id().to_string(),
                    "workflow_review_id": wfr.to_string(),
                    "project_alias": "homelab",
                    "kind": "decide",
                    "status": "pending",
                }),
            );
        }
        let store = self.store();
        let job = store
            .claim("saga-coordinator")
            .map_err(|e| e.to_string())?
            .ok_or("no verdict action was claimed")?;
        store.process(&job).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn repair_task(&self) -> Option<Value> {
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        let source = self.source_task.expect("source seeded").to_string();
        db.tasks
            .values()
            .find(|row| {
                row["parent_task_id"] == json!(source)
                    && row["mode"] == json!("implement")
                    && row["id"] != json!(source)
            })
            .cloned()
    }

    /// The repair worker finishes the repair task; in the
    /// identical case the recorded stagnation evidence lands
    /// with the new round.
    fn complete_repair(&mut self, approve: bool) -> Result<(), String> {
        let repair = self.repair_task().ok_or("no repair task to complete")?;
        let repair_id = Uuid::parse_str(repair["id"].as_str().unwrap_or("")).unwrap_or_default();
        let candidate = if self.identical_retry {
            self.first_candidate.clone()
        } else {
            "candidate v2: the boundary case is handled".to_string()
        };
        self.source_task = Some(repair_id);
        self.seed_round(repair_id, &candidate, 1);
        if self.identical_retry {
            // The finish path recorded that this candidate
            // repeats the lineage's earlier digest.
            let db = self.db();
            let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
            let wfr = self.workflow_review.expect("round seeded").to_string();
            let local_id = db.workflow_reviews[&wfr]["source_review_id"]
                .as_str()
                .unwrap_or("")
                .to_string();
            if let Some(row) = db.reviews.get_mut(&local_id) {
                row["stagnant_rounds"] = json!(1);
            }
            let root = repair["repair_root_task_id"]
                .as_str()
                .unwrap_or("")
                .to_string();
            db.budgets.insert(
                root,
                json!({
                    "repair_rounds": 1,
                    "stagnant_rounds": 1,
                    "policy": {"max_rounds": 3, "max_stagnant_rounds": 1},
                }),
            );
        }
        self.admit_reviewer()?;
        if approve {
            self.apply_verdict("approve", json!([]))?;
        }
        Ok(())
    }

    fn workflow_row(&self) -> Value {
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows[&workflow_id().to_string()].clone()
    }
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the saga harness can assemble an in-memory Forge from boot memory doubles",
            |w: &mut World, _| {
                w.db = Some(shared_db());
                Ok(())
            },
        )
        .given(
            "the worker can complete an implementation task that awaits review",
            |w: &mut World, _| {
                w.seed_workflow();
                Ok(())
            },
        )
        .given(
            "the worker can produce the identical candidate digest on retry",
            |w: &mut World, _| {
                w.identical_retry = true;
                Ok(())
            },
        )
        .when(
            "the peer review returns a defect verdict and the repair round then passes review",
            |w: &mut World, _| {
                w.admit_reviewer()?;
                w.apply_verdict(
                    "revise",
                    json!([{
                        "finding_id": "F-1",
                        "category": "source",
                        "summary": "The candidate misses the boundary case.",
                        "status": "open",
                    }]),
                )?;
                // Snapshot the moment the defect verdict
                // landed, before the repair round runs.
                let phase = w.workflow_row()["phase"].as_str().unwrap_or("").to_string();
                w.repair_snapshot = Some((w.repair_task().is_some(), phase));
                w.complete_repair(true)
            },
        )
        .when(
            "the peer review returns a defect verdict",
            |w: &mut World, _| {
                w.admit_reviewer()?;
                w.apply_verdict(
                    "revise",
                    json!([{
                        "finding_id": "F-1",
                        "category": "source",
                        "summary": "The candidate misses the boundary case.",
                        "status": "open",
                    }]),
                )
            },
        )
        .when(
            "the worker completes the repair round",
            |w: &mut World, _| {
                w.complete_repair(false)?;
                w.apply_verdict(
                    "revise",
                    json!([{
                        "finding_id": "F-1",
                        "category": "source",
                        "summary": "The candidate still misses the boundary case.",
                        "status": "open",
                    }]),
                )
            },
        )
        .then(
            "a repair task is queued and the workflow is in phase repair",
            |w: &mut World, _| {
                let (exists, phase) = w
                    .repair_snapshot
                    .clone()
                    .ok_or("no defect snapshot was taken")?;
                ensure(exists, "no repair task was queued")?;
                ensure(
                    phase == "repair",
                    format!("phase after the defect verdict was {phase}"),
                )
            },
        )
        .then(
            "the workflow advances toward publication",
            |w: &mut World, _| {
                let workflow = w.workflow_row();
                ensure(
                    workflow["phase"] == json!("publishing"),
                    format!("phase was {}", workflow["phase"]),
                )
            },
        )
        .then("the rounds share one workflow", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(
                db.workflow_reviews.len() == 2,
                "the two rounds were not recorded on one workflow",
            )?;
            ensure(
                db.workflow_reviews
                    .values()
                    .all(|row| row["workflow_id"] == json!(workflow_id().to_string())),
                "a round names another workflow",
            )
        })
        .then(
            "the workflow escalates as the repair budget is spent",
            |w: &mut World, _| {
                let workflow = w.workflow_row();
                ensure(
                    workflow["phase"] == json!("escalated"),
                    format!("phase was {}", workflow["phase"]),
                )
            },
        )
        .then(
            "no further automatic round is queued",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let queued = db
                    .tasks
                    .values()
                    .filter(|row| row["status"] == json!("queued"))
                    .count();
                ensure(queued == 0, format!("{queued} tasks are still queued"))
            },
        )
}

#[test]
fn saga_review_rounds_feature() {
    let report = verify(
        include_str!("../features/saga_review_rounds.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_review_rounds.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}

#[path = "saga_preparation_ingress/cases.rs"]
mod preparation_ingress;
