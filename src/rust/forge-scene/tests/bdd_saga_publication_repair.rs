//! Layer 3 voice-checked BDD bindings for `features/saga_publication_repair.feature`
//! over real `MergeWorker`, `PublicationWorker`, `ReviewWorker`, `GitRepositoryProvider`,
//! `ProcessCommandExecutor<MemoryProcessClient>`, `WorkflowStore`, and `WorkflowCoordinator`,
//! sharing `saga_harness::SagaDb`.

use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ExitStatus, ProcessError, ProcessRequest, ProcessResponse};
use forge_core::io_client::IoClient;
use forge_scene::bdd::{check_voice, ensure, parse, verify, Steps};
use forge_work::decision_requests::{PlanDecideRequest, ReviewDecideRequest};
use forge_work::execution_policy::sha256_canonical;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_error::WorkError;
use forge_work::work_events::escalation_cause;
use forge_work::work_requests::ResumeRequest;
use forge_work::workflow::{
    CoordinatorConfig, WorkflowCoordinator, WorkflowDecisionPort, WorkflowStore,
};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
use forge_work_publication::delivery_stores::{
    MergeStorePort, NativeMergeFailureError, RequireLease,
};
use forge_work_publication::merge::{
    MergeProviderPort, MergeRepairPort, MergeSourceSyncPort, MergeWorker,
};
use forge_work_publication::publication::{PublicationClaimPort, PublicationWorker};
use forge_work_publication::publication_clients::{
    GitHubPullRequestClient, GitRepositoryProvider, ProcessCommandExecutor, ProviderError,
    PublicationError,
};
use forge_work_publication::publication_config::{
    parse_config as parse_pub_config, PublicationConfig,
};
use forge_work_worker::config::WorkerConfig;
use forge_work_worker::config_profile::{AccountConfig, DatabaseConfig};
use forge_work_worker::review_candidate::ReviewedCandidateProvider;
use forge_work_worker::review_ports::{
    ChecksPort, ReviewError, ReviewSnapshot, ReviewStorePort, SnapshotFileData, SnapshotPort,
    StoreFailure, VerificationFailure, VerificationReportData,
};
use forge_work_worker::review_worker::{ReviewConfig, ReviewWorker};
use serde_json::{json, Value};
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[allow(
    dead_code,
    unused_variables,
    clippy::map_entry,
    clippy::needless_question_mark
)]
#[path = "saga_harness.rs"]
mod saga_harness;
use saga_harness::{record_event, shared_db, SharedDb};

const FEATURE: &str = include_str!("../features/saga_publication_repair.feature");

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// RAII temporary workspace guard guaranteeing all temp state is removed on drop.
struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let base = std::env::temp_dir();
        for _ in 0..128 {
            let candidate = base.join(format!(
                "{prefix}-{}-{}",
                std::process::id(),
                TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&candidate) {
                Ok(()) => {
                    let canonical = std::fs::canonicalize(&candidate).unwrap_or(candidate);
                    return Self { path: canonical };
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("failed to create RAII temp dir {candidate:?}: {err}"),
            }
        }
        panic!("exhausted RAII temp directory names");
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Thin `IoClient` wrapper around [`MemoryProcessClient`] that materializes the empty
/// target directory when a scripted `git clone ... <target>` succeeds, allowing
/// `GitRepositoryProvider::prepare_inner` to run its real snapshot/staging flow and hit
/// `git diff --cached --name-only -z` -> `no_source_changes` (`publication_clients.rs:1324`).
struct CloningMemoryProcess {
    inner: MemoryProcessClient,
}

impl CloningMemoryProcess {
    fn new(inner: MemoryProcessClient) -> Self {
        Self { inner }
    }
}

impl IoClient for CloningMemoryProcess {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let clone_target = request
            .argv
            .windows(2)
            .find(|pair| pair[0] == "clone")
            .and_then(|_| request.argv.last().cloned());
        let response = self.inner.execute(request)?;
        if response.status == ExitStatus::Exited(0) {
            if let Some(target) = clone_target {
                let _ = std::fs::create_dir_all(target);
            }
        }
        Ok(response)
    }
}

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
        "auto_merge": true,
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
        _handoff: &forge_work::operator_dtos::AuthorHandoff,
        _project: &str,
        _recipe: &PinnedRecipe,
        _workspace_digest: Option<&str>,
        _authority: &forge_work::agent_handoff::BoundAuthorHandoffAuthority,
    ) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
}

/// Shared store adapter over `saga_harness::SharedDb` implementing `MergeStorePort`,
/// `PublicationClaimPort`, and `ReviewStorePort` with faithful SQL budget /
/// `merge_finish` / `native_merge_failure` / `review_finish` semantics.
#[derive(Clone)]
struct SagaDeliveryStore {
    db: SharedDb,
    state: Arc<Mutex<DeliveryBudgetState>>,
}

struct DeliveryBudgetState {
    repair_budget: usize,
    repair_attempts: usize,
}

impl SagaDeliveryStore {
    fn new(db: SharedDb, repair_budget: usize) -> Self {
        Self {
            db,
            state: Arc::new(Mutex::new(DeliveryBudgetState {
                repair_budget,
                repair_attempts: 0,
            })),
        }
    }

    fn repair_attempts(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .repair_attempts
    }
}

impl MergeStorePort for SagaDeliveryStore {
    fn merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let candidate_id = db
            .actions
            .iter()
            .find(|(_, row)| {
                row["kind"].as_str() == Some("merge")
                    && row["status"].as_str() == Some("pending")
                    && db
                        .workflows
                        .get(row["workflow_id"].as_str().unwrap_or(""))
                        .and_then(|wf| wf["enabled"].as_bool())
                        != Some(false)
            })
            .map(|(id, _)| id.clone());
        let Some(id) = candidate_id else {
            return Ok(None);
        };
        let lease_token = Uuid::new_v4().to_string();
        let row = db.actions.get_mut(&id).expect("merge action present");
        row["status"] = json!("leased");
        row["leased_by"] = json!(worker_id);
        row["lease_token"] = json!(lease_token);
        row["lease_expires_at"] = json!("2026-11-27T04:00:00+00:00");
        Ok(Some(row.clone()))
    }

    fn merge_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let id = job["merge_id"].as_str().unwrap_or("");
        Ok(db
            .actions
            .get(id)
            .map(|row| {
                row["status"].as_str() == Some("leased") && row["lease_token"] == job["lease_token"]
            })
            .unwrap_or(false))
    }

    fn merge_intent(&self, job: &Value, intent: &Value) -> Result<Value, ProviderError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let id = job["merge_id"].as_str().unwrap_or("");
        let row = db
            .actions
            .get_mut(id)
            .ok_or_else(|| ProviderError::Other("unknown merge action".to_string()))?;
        row["intent"] = intent.clone();
        Ok(intent.clone())
    }

    fn merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
    ) -> Result<Value, ProviderError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let action_id = job["merge_id"].as_str().unwrap_or("").to_string();
        let wf_id = job["workflow_id"].as_str().unwrap_or("").to_string();
        let task_id_str = job["task_id"].as_str().unwrap_or("").to_string();
        let project = job["project_alias"]
            .as_str()
            .unwrap_or("homelab")
            .to_string();
        let stored_status = if status == "merged" {
            "completed"
        } else {
            status
        };
        let finish_receipt = json!({
            "status": status,
            "receipt": receipt,
        });
        if let Some(row) = db.actions.get_mut(&action_id) {
            row["status"] = json!(stored_status);
            row["finish_token"] = job["lease_token"].clone();
            row["finish_receipt"] = finish_receipt.clone();
            row["lease_token"] = Value::Null;
            row["lease_expires_at"] = Value::Null;
        }
        let summary = receipt["summary"].as_str().unwrap_or("").to_string();
        let coordinator_actor = Actor::new(ActorKind::Coordinator, "coordinator-1");
        if status == "merged" {
            if let Some(wf) = db.workflows.get_mut(&wf_id) {
                wf["phase"] = json!("completed");
                wf["escalation_reason"] = json!("");
            }
            let task_keys: Vec<String> = db
                .tasks
                .values()
                .filter(|task| {
                    task["workflow_id"].as_str() == Some(&wf_id)
                        && task["workflow_review_id"].is_null()
                        && task["status"].as_str() == Some("awaiting_review")
                })
                .map(|task| task["id"].as_str().unwrap_or("").to_string())
                .collect();
            for key in task_keys {
                if let Some(task) = db.tasks.get_mut(&key) {
                    task["status"] = json!("completed");
                    let rev = task["revision"].as_i64().unwrap_or(1) + 1;
                    task["revision"] = json!(rev);
                }
            }
            if let Ok(task_uuid) = Uuid::parse_str(&task_id_str) {
                record_event(
                    &mut db,
                    &project,
                    task_uuid,
                    "checkpoint",
                    json!({
                        "status": "merged",
                        "merge_id": action_id,
                        "merge_commit": receipt["merge_commit"],
                        "candidate_commit": receipt["candidate_commit"],
                    }),
                    &Actor::new(ActorKind::Service, "forge-merge-worker"),
                    None,
                    None,
                    false,
                );
            }
        } else {
            let cause = if summary.contains("budget") {
                "budget_exhausted".to_string()
            } else {
                escalation_cause(&summary, None).unwrap_or_else(|_| "handoff".to_string())
            };
            let root_id_str = db
                .workflows
                .get(&wf_id)
                .and_then(|wf| wf["root_task_id"].as_str())
                .unwrap_or(&task_id_str)
                .to_string();
            if let Some(wf) = db.workflows.get_mut(&wf_id) {
                wf["enabled"] = json!(false);
                wf["phase"] = json!("escalated");
                wf["escalation_reason"] = json!(summary);
                wf["escalation_cause"] = json!(cause);
            }
            if let Ok(task_uuid) = Uuid::parse_str(&task_id_str) {
                record_event(
                    &mut db,
                    &project,
                    task_uuid,
                    "checkpoint",
                    json!({
                        "status": status,
                        "merge_id": action_id,
                        "summary": receipt["summary"],
                        "escalation_cause": cause,
                    }),
                    &Actor::new(ActorKind::Service, "forge-merge-worker"),
                    None,
                    None,
                    false,
                );
            }
            if let Ok(root_uuid) = Uuid::parse_str(&root_id_str) {
                record_event(
                    &mut db,
                    &project,
                    root_uuid,
                    "escalated",
                    json!({
                        "workflow_id": wf_id,
                        "phase": "escalated",
                        "escalation_reason": receipt["summary"],
                        "escalation_cause": cause,
                    }),
                    &coordinator_actor,
                    None,
                    None,
                    false,
                );
            }
        }
        Ok(finish_receipt)
    }

    fn native_merge_failure(
        &self,
        job: &Value,
        outcome: &Value,
    ) -> Result<Value, NativeMergeFailureError> {
        {
            let mut budget = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if budget.repair_attempts >= budget.repair_budget {
                return Err(NativeMergeFailureError::Conflict);
            }
            budget.repair_attempts += 1;
        }
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let action_id = job["merge_id"].as_str().unwrap_or("").to_string();
        let wf_id = job["workflow_id"].as_str().unwrap_or("").to_string();
        let task_id_str = job["task_id"].as_str().unwrap_or("").to_string();
        let project = job["project_alias"]
            .as_str()
            .unwrap_or("homelab")
            .to_string();

        let source_task = db
            .tasks
            .get(&task_id_str)
            .cloned()
            .ok_or_else(|| NativeMergeFailureError::Other("missing source task".to_string()))?;
        let wf = db
            .workflows
            .get(&wf_id)
            .cloned()
            .ok_or_else(|| NativeMergeFailureError::Other("missing workflow".to_string()))?;
        let root_task_id = wf["root_task_id"]
            .as_str()
            .unwrap_or(&task_id_str)
            .to_string();
        let correlation_id = source_task["correlation_id"].clone();
        let child_task_id = Uuid::new_v4();
        let source_review_id = outcome["source_review_id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let feedback_id = Uuid::new_v4().to_string();

        let receipt = json!({
            "policy": "forge-native-delivery-repair-v1",
            "status": "repair",
            "merge_id": action_id,
            "workflow_id": wf_id,
            "source_review_id": source_review_id,
            "feedback_id": feedback_id,
            "repair_task_id": child_task_id.to_string(),
            "failure": outcome,
        });

        if let Some(action) = db.actions.get_mut(&action_id) {
            action["status"] = json!("handoff");
            action["finish_token"] = job["lease_token"].clone();
            action["finish_receipt"] = receipt.clone();
            action["lease_token"] = Value::Null;
            action["lease_expires_at"] = Value::Null;
        }
        if let Some(wf_row) = db.workflows.get_mut(&wf_id) {
            wf_row["phase"] = json!("repair");
        }
        if let Ok(src_uuid) = Uuid::parse_str(&task_id_str) {
            record_event(
                &mut db,
                &project,
                src_uuid,
                "checkpoint",
                receipt.clone(),
                &Actor::new(ActorKind::Service, "forge-coding-reconciler"),
                None,
                None,
                false,
            );
        }

        let created_at = db.now_iso();
        db.tasks.insert(
            child_task_id.to_string(),
            json!({
                "id": child_task_id.to_string(),
                "workflow_id": wf_id,
                "project_alias": project,
                "parent_task_id": task_id_str,
                "repair_root_task_id": root_task_id,
                "plan_decision_id": source_task["plan_decision_id"],
                "scope_plan_decision_id": source_task["scope_plan_decision_id"],
                "workflow_review_id": Value::Null,
                "mode": "implement",
                "status": "queued",
                "revision": 1,
                "correlation_id": correlation_id,
                "base_revision": outcome["integration_base"],
                "feedback_id": feedback_id,
                "created_at": created_at,
            }),
        );
        record_event(
            &mut db,
            &project,
            child_task_id,
            "queued",
            json!({
                "mode": "implement",
                "repair_for_task_id": task_id_str,
                "source_review_id": source_review_id,
                "feedback_id": feedback_id,
                "correlation_id": correlation_id,
            }),
            &Actor::new(ActorKind::Service, "forge-coding-reconciler"),
            None,
            None,
            true,
        );

        Ok(receipt)
    }
}

impl PublicationClaimPort for SagaDeliveryStore {
    fn publication_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn publication_claim_for_branch_policy(
        &self,
        _worker_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn review_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let review_key = db
            .reviews
            .iter()
            .find(|(_, row)| row["status"].as_str() == Some("pending"))
            .map(|(id, _)| id.clone());
        let Some(id) = review_key else {
            return Ok(None);
        };
        let lease_token = Uuid::new_v4().to_string();
        let row = db.reviews.get_mut(&id).expect("review present");
        row["status"] = json!("checking");
        row["leased_by"] = json!(worker_id);
        row["lease_token"] = json!(lease_token);
        Ok(Some(row.clone()))
    }
    fn review_claim_for_branch_policy(
        &self,
        worker_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        self.review_claim(worker_id)
    }
    fn merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        MergeStorePort::merge_claim(self, worker_id)
    }
    fn publication_renew(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }
    fn publication_finish(
        &self,
        _job: &Value,
        status: &str,
        _summary: &str,
        _branch: Option<&str>,
        _commit_sha: Option<&str>,
        _pr_url: Option<&str>,
    ) -> Result<Value, ProviderError> {
        Ok(json!({"status": status}))
    }
}

impl ReviewStorePort for SagaDeliveryStore {
    fn review_renew(&self, job: &Value) -> Result<bool, StoreFailure> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let id = job["review_id"].as_str().unwrap_or("");
        Ok(db
            .reviews
            .get(id)
            .map(|row| {
                row["status"].as_str() == Some("checking")
                    && row["lease_token"] == job["lease_token"]
            })
            .unwrap_or(false))
    }

    fn review_finish(&self, job: &Value, outcome: &Value) -> Result<Value, StoreFailure> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let review_id = job["review_id"].as_str().unwrap_or("").to_string();
        let task_id_str = job["task_id"].as_str().unwrap_or("").to_string();
        let project = job["project_alias"]
            .as_str()
            .unwrap_or("homelab")
            .to_string();
        let disposition = outcome["disposition"].as_str().unwrap_or("handoff");
        if let Some(row) = db.reviews.get_mut(&review_id) {
            row["status"] = json!(disposition);
            row["reason"] = outcome["reason"].clone();
            row["verification"] = outcome["verification"].clone();
            row["finish_token"] = job["lease_token"].clone();
            row["finish_receipt"] = outcome.clone();
        }
        if let Ok(task_uuid) = Uuid::parse_str(&task_id_str) {
            record_event(
                &mut db,
                &project,
                task_uuid,
                "checkpoint",
                json!({
                    "review_id": review_id,
                    "status": disposition,
                    "reason": outcome["reason"],
                }),
                &Actor::new(ActorKind::Service, "forge-review-worker"),
                None,
                None,
                false,
            );
        }
        Ok(outcome.clone())
    }
}

#[derive(Clone, Copy)]
enum ScriptedMergeOutcome {
    Merged,
    VerificationFailure,
    MutableConflict,
}

struct ScriptedMergeProvider {
    outcomes: VecDeque<ScriptedMergeOutcome>,
    main_head_sha: String,
    expected_main_sha: String,
    merge_commit_sha: String,
}

impl ScriptedMergeProvider {
    fn new(outcomes: impl IntoIterator<Item = ScriptedMergeOutcome>) -> Self {
        Self {
            outcomes: outcomes.into_iter().collect(),
            main_head_sha: "b".repeat(40),
            expected_main_sha: "b".repeat(40),
            merge_commit_sha: "c".repeat(40),
        }
    }
}

impl MergeProviderPort for ScriptedMergeProvider {
    fn prepare(&mut self, _job: &Value) -> Result<Value, ProviderError> {
        Ok(json!({
            "expected_main": self.expected_main_sha,
            "merge_commit": self.merge_commit_sha,
        }))
    }

    fn validate_intent(&self, _job: &Value, _intent: &Value) -> Result<Value, ProviderError> {
        Ok(json!({"valid": true}))
    }

    fn apply(
        &mut self,
        _job: &Value,
        _intent: &Value,
        _require_lease: RequireLease,
    ) -> Result<(), ProviderError> {
        match self
            .outcomes
            .pop_front()
            .unwrap_or(ScriptedMergeOutcome::Merged)
        {
            ScriptedMergeOutcome::Merged => Ok(()),
            ScriptedMergeOutcome::VerificationFailure => Err(ProviderError::Publication(
                PublicationError::Code("merge_main_requires_reverification".to_string()),
            )),
            ScriptedMergeOutcome::MutableConflict => Err(ProviderError::Publication(
                PublicationError::Code("main_merge_conflict".to_string()),
            )),
        }
    }

    fn reconcile(&mut self, _job: &Value, _intent: &Value) -> Result<bool, ProviderError> {
        Ok(false)
    }

    fn main_head(&mut self, _job: &Value) -> Result<String, ProviderError> {
        Ok(self.main_head_sha.clone())
    }
}

struct NoopMergeSourceSync;

impl MergeSourceSyncPort for NoopMergeSourceSync {
    fn synchronize(
        &mut self,
        _job: &Value,
        _intent: &Value,
        _require_lease: RequireLease,
    ) -> Result<(), ProviderError> {
        Ok(())
    }
}

struct ScriptedMergeRepair {
    candidate_commit: String,
    source_review_id: Option<Uuid>,
}

impl MergeRepairPort for ScriptedMergeRepair {
    fn prepare(
        &mut self,
        job: &Value,
        current_main: &str,
        _require_lease: RequireLease,
    ) -> Result<Value, ProviderError> {
        let seed = self.source_review_id.unwrap_or_else(Uuid::new_v4);
        Ok(json!({
            "version": 1,
            "reason": "merge_main_requires_reverification",
            "summary": "Main verification failed during merge; bounded repair required.",
            "source_review_id": seed.to_string(),
            "candidate_commit": self.candidate_commit,
            "candidate_workspace_digest": "d".repeat(64),
            "integration_base": current_main,
            "gate_manifest_sha256": job["gate_manifest_sha256"],
            "gate_source_sha256": "e".repeat(64),
            "tested_candidate_commit": job["candidate_commit"],
            "evidence_digest": "f".repeat(64),
            "findings": [{
                "finding_id": "jenkins-ci-1",
                "category": "source",
                "summary": "Candidate failed integrated verification on main.",
                "status": "open",
            }],
            "build": {
                "provider": "jenkins",
                "job": "forge-native-candidate",
                "action_id": job["merge_id"],
                "queue_id": 101,
                "build_number": 7,
            },
            "no_merge_confirmed": true,
            "delivery_failure": {
                "version": 1,
                "tested_candidate": job["candidate_commit"],
                "current_main": current_main,
                "build": {
                    "provider": "jenkins",
                    "job": "forge-native-candidate",
                    "action_id": job["merge_id"],
                    "queue_id": 101,
                    "build_number": 7,
                },
                "conflict_paths": [],
            },
        }))
    }
}

struct StaticSnapshotPort {
    snapshot: ReviewSnapshot,
}

impl SnapshotPort for StaticSnapshotPort {
    fn create(&mut self, _job: &Value) -> Result<ReviewSnapshot, ReviewError> {
        Ok(self.snapshot.clone())
    }
}

struct NoopChecksPort;

impl ChecksPort for NoopChecksPort {
    fn quiesce(&mut self, _job: &Value) -> Result<(), ReviewError> {
        Ok(())
    }

    fn run(
        &mut self,
        _job: &Value,
        _repo: &Path,
        _lost: &AtomicBool,
    ) -> Result<VerificationReportData, VerificationFailure> {
        Ok(VerificationReportData {
            checks_passed: true,
            category: String::new(),
            code: String::new(),
            summary: String::new(),
            toolchain: "rust".to_string(),
            checks: Vec::new(),
            findings: Vec::new(),
            evidence_digest: "e".repeat(64),
            cleanup_confirmed: true,
            retry_observation: None,
        })
    }
}

fn build_worker_and_pub_config(root: &Path) -> (WorkerConfig, PublicationConfig) {
    let canonical = root.join("canonical");
    let home = root.join("home");
    let workspaces = root.join("workspaces");
    let state = root.join("state");
    for dir in [&canonical, &home, &workspaces, &state] {
        std::fs::create_dir_all(dir).expect("create temp dir");
    }
    let worker = WorkerConfig {
        worker_id: "pub-worker-1".to_string(),
        owner: "owner".to_string(),
        database: DatabaseConfig {
            host: PathBuf::from("/run/postgresql"),
            port: 5432,
            name: "forge".to_string(),
            user: "forge".to_string(),
            reconciler_user: "forge_coding_reconciler".to_string(),
            passfile: None,
        },
        account: AccountConfig {
            user: "forge".to_string(),
            uid: 1000,
            gid: 1000,
            home: home.clone(),
        },
        workspace_root: workspaces,
        state_root: state,
        projects: vec![("homelab".to_string(), canonical)],
        profiles: Vec::new(),
        binaries: Vec::new(),
        allow_implement: false,
        usage: None,
        autonomous_projects: vec!["homelab".to_string()],
        codex_session_ttl_seconds: 3600,
        usage_only_profiles: Vec::new(),
        external_reviews: false,
        grok_transport: "headless-v1".to_string(),
        resource_profile: "forge-native".to_string(),
        build_results_root: None,
        source_path: None,
    };
    let raw = json!({
        "worker_config": "/srv/worker.json",
        "repositories": {"homelab": "roachmaster/homelab"},
        "github_config_dir": home.join(".config/gh").to_string_lossy(),
        "merge_enabled": true,
    });
    let pub_cfg = parse_pub_config(&raw, &worker, None).expect("valid publication config");
    std::fs::create_dir_all(pub_cfg.state_root()).expect("create publication state root");
    (worker, pub_cfg)
}

fn coordinator_store(db: SharedDb) -> Rc<WorkflowStore> {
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
                .expect("valid policy"),
        )],
        repair_policy: json!({}),
        workflow_policy_compatibility: "forge-autonomy-v1".to_string(),
    };
    Rc::new(WorkflowStore::new(
        config,
        Box::new(ResolvingCatalog { profiles }),
        Box::new(saga_harness::SagaTxFactory { db }),
        Box::new(SagaDecisions),
        Box::new(native_matcher),
        false,
    ))
}

struct World {
    temp_guard: Option<TempDirGuard>,
    db: Option<SharedDb>,
    delivery_store: Option<SagaDeliveryStore>,
    pub_config: Option<PublicationConfig>,
    merge_outcomes: VecDeque<ScriptedMergeOutcome>,
    workflow_id: Uuid,
    root_task_id: Uuid,
    impl_task_id: Uuid,
    decision_id: Uuid,
    correlation_id: String,
    configured_budget: usize,
    round: u64,
    no_source_changes_proc: Option<MemoryProcessClient>,
    no_source_changes_prepared: bool,
    repair_task_ids: Vec<Uuid>,
    last_merge_id: Option<Uuid>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            temp_guard: None,
            db: None,
            delivery_store: None,
            pub_config: None,
            merge_outcomes: VecDeque::new(),
            workflow_id: Uuid::from_u128(901),
            root_task_id: Uuid::from_u128(902),
            impl_task_id: Uuid::from_u128(903),
            decision_id: Uuid::from_u128(904),
            correlation_id: Uuid::from_u128(999).to_string(),
            configured_budget: 2,
            round: 0,
            no_source_changes_proc: None,
            no_source_changes_prepared: false,
            repair_task_ids: Vec::new(),
            last_merge_id: None,
        }
    }
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("db seeded")
    }

    fn coordinator(&self) -> WorkflowCoordinator {
        WorkflowCoordinator::new(coordinator_store(self.db()), "coord-1", 1)
    }

    fn seed_approved_implementation(&mut self) {
        let guard = TempDirGuard::new("forge-saga-pub");
        let (_, pub_cfg) = build_worker_and_pub_config(guard.path());
        let db = self.db();
        let snap = snapshot();
        let commit_sha = format!("{:040x}", 1);
        let pub_id = Uuid::new_v4();
        let review_id = Uuid::new_v4();
        let attempt_id = Uuid::new_v4();
        let gate_digest = "a".repeat(64);
        let base_rev = "b".repeat(40);
        {
            let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
            let now = db.now_iso();
            db.workflows.insert(
                self.workflow_id.to_string(),
                json!({
                    "id": self.workflow_id.to_string(),
                    "workflow_id": self.workflow_id.to_string(),
                    "project_alias": "homelab",
                    "root_task_id": self.root_task_id.to_string(),
                    "phase": "publishing",
                    "enabled": true,
                    "snapshot": snap,
                    "policy_digest": snap["policy_digest"],
                    "escalation_reason": "",
                }),
            );
            db.tasks.insert(
                self.root_task_id.to_string(),
                json!({
                    "id": self.root_task_id.to_string(),
                    "workflow_id": self.workflow_id.to_string(),
                    "project_alias": "homelab",
                    "mode": "plan",
                    "status": "completed",
                    "revision": 1,
                    "correlation_id": self.correlation_id,
                    "created_at": now,
                }),
            );
            db.attempts.insert(
                attempt_id.to_string(),
                json!({
                    "id": attempt_id.to_string(),
                    "attempt_id": attempt_id.to_string(),
                    "task_id": self.impl_task_id.to_string(),
                    "phase": "finished",
                    "result_sha256": "1".repeat(64),
                }),
            );
            db.tasks.insert(
                self.impl_task_id.to_string(),
                json!({
                    "id": self.impl_task_id.to_string(),
                    "workflow_id": self.workflow_id.to_string(),
                    "project_alias": "homelab",
                    "parent_task_id": self.root_task_id.to_string(),
                    "plan_decision_id": self.decision_id.to_string(),
                    "scope_plan_decision_id": self.decision_id.to_string(),
                    "workflow_review_id": Value::Null,
                    "mode": "implement",
                    "status": "awaiting_review",
                    "latest_attempt_id": attempt_id.to_string(),
                    "revision": 1,
                    "correlation_id": self.correlation_id,
                    "base_revision": base_rev,
                    "created_at": now,
                }),
            );
            db.reviews.insert(
                review_id.to_string(),
                json!({
                    "id": review_id.to_string(),
                    "review_id": review_id.to_string(),
                    "task_id": self.impl_task_id.to_string(),
                    "attempt_id": attempt_id.to_string(),
                    "plan_decision_id": self.decision_id.to_string(),
                    "scope_plan_decision_id": self.decision_id.to_string(),
                    "candidate_commit": commit_sha,
                    "gate_manifest_sha256": gate_digest,
                    "status": "approved",
                    "verification": {
                        "checks_passed": true,
                        "cleanup_confirmed": true,
                    },
                }),
            );
            db.publications.insert(
                pub_id.to_string(),
                json!({
                    "publication_id": pub_id.to_string(),
                    "workflow_id": self.workflow_id.to_string(),
                    "task_id": self.impl_task_id.to_string(),
                    "attempt_id": attempt_id.to_string(),
                    "review_id": review_id.to_string(),
                    "target_publication_id": pub_id.to_string(),
                    "project_alias": "homelab",
                    "status": "published",
                    "commit_sha": commit_sha,
                    "candidate_commit": commit_sha,
                    "pr_url": "https://github.com/roachmaster/homelab/pull/42",
                    "policy_digest": snap["policy_digest"],
                    "created_at": now,
                }),
            );
            record_event(
                &mut db,
                "homelab",
                self.impl_task_id,
                "queued",
                json!({"mode": "implement", "correlation_id": self.correlation_id}),
                &Actor::new(ActorKind::Coordinator, "coord-1"),
                None,
                None,
                true,
            );
        }
        self.temp_guard = Some(guard);
        self.pub_config = Some(pub_cfg);
        self.delivery_store = Some(SagaDeliveryStore::new(self.db(), self.configured_budget));
    }

    fn run_next_merge(&mut self, with_repair_sources: bool) -> Result<(), String> {
        self.round += 1;
        self.coordinator()
            .run_once(1.0)
            .map_err(|e| format!("coordinator run_once failed: {e}"))?;
        let store = self
            .delivery_store
            .clone()
            .expect("delivery store initialized");
        let job = MergeStorePort::merge_claim(&store, "merger-1")
            .map_err(|e| format!("merge_claim failed: {e:?}"))?
            .ok_or("expected queued merge action from WorkflowCoordinator")?;
        self.last_merge_id = job["merge_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok());
        let pub_cfg = self.pub_config.clone().expect("publication config set");
        let next_outcome = self
            .merge_outcomes
            .pop_front()
            .unwrap_or(ScriptedMergeOutcome::Merged);
        let provider = Box::new(ScriptedMergeProvider::new([next_outcome]));
        let repair_port: Option<Box<dyn MergeRepairPort>> = if with_repair_sources {
            Some(Box::new(ScriptedMergeRepair {
                candidate_commit: format!("{:040x}", 100 + self.round),
                source_review_id: None,
            }))
        } else {
            None
        };
        let mut worker = MergeWorker {
            config: pub_cfg,
            store: Arc::new(store),
            provider,
            source_sync: Box::new(NoopMergeSourceSync),
            stop: Arc::new(AtomicBool::new(false)),
            native_ci: None,
            repair_sources: repair_port,
            branch_provider: None,
        };
        let res = worker.process(&job);
        if matches!(next_outcome, ScriptedMergeOutcome::Merged) {
            res.map_err(|e| format!("expected clean merge, got: {e:?}"))?;
        }
        Ok(())
    }

    fn complete_queued_repair(&mut self) -> Result<Uuid, String> {
        let db = self.db();
        let (repair_id, new_commit, new_pub_id, new_review_id, new_attempt_id, corr_id) = {
            let mut db = db.lock().unwrap_or_else(|p| p.into_inner());
            let repair_key = db
                .tasks
                .iter()
                .find(|(_, t)| {
                    t["workflow_id"].as_str() == Some(&self.workflow_id.to_string())
                        && t["status"].as_str() == Some("queued")
                })
                .map(|(id, _)| id.clone())
                .ok_or("expected queued repair task")?;
            let repair_uuid = Uuid::parse_str(&repair_key).expect("uuid");
            let new_attempt_id = Uuid::new_v4();
            let new_review_id = Uuid::new_v4();
            let new_pub_id = Uuid::new_v4();
            let new_commit = format!("{:040x}", 200 + self.round);
            let now = db.now_iso();
            let policy_digest =
                db.workflows[&self.workflow_id.to_string()]["policy_digest"].clone();
            let corr_id = db.tasks[&repair_key]["correlation_id"]
                .as_str()
                .unwrap_or("")
                .to_string();

            db.attempts.insert(
                new_attempt_id.to_string(),
                json!({
                    "id": new_attempt_id.to_string(),
                    "attempt_id": new_attempt_id.to_string(),
                    "task_id": repair_key,
                    "phase": "finished",
                    "result_sha256": "2".repeat(64),
                }),
            );
            if let Some(task) = db.tasks.get_mut(&repair_key) {
                task["status"] = json!("awaiting_review");
                task["latest_attempt_id"] = json!(new_attempt_id.to_string());
                task["revision"] = json!(2);
            }
            db.reviews.insert(
                new_review_id.to_string(),
                json!({
                    "id": new_review_id.to_string(),
                    "review_id": new_review_id.to_string(),
                    "task_id": repair_key,
                    "attempt_id": new_attempt_id.to_string(),
                    "plan_decision_id": self.decision_id.to_string(),
                    "scope_plan_decision_id": self.decision_id.to_string(),
                    "candidate_commit": new_commit,
                    "gate_manifest_sha256": "a".repeat(64),
                    "status": "approved",
                    "verification": {
                        "checks_passed": true,
                        "cleanup_confirmed": true,
                    },
                }),
            );
            db.publications.insert(
                new_pub_id.to_string(),
                json!({
                    "publication_id": new_pub_id.to_string(),
                    "workflow_id": self.workflow_id.to_string(),
                    "task_id": repair_key,
                    "attempt_id": new_attempt_id.to_string(),
                    "review_id": new_review_id.to_string(),
                    "target_publication_id": new_pub_id.to_string(),
                    "project_alias": "homelab",
                    "status": "published",
                    "commit_sha": new_commit,
                    "candidate_commit": new_commit,
                    "pr_url": "https://github.com/roachmaster/homelab/pull/43",
                    "policy_digest": policy_digest,
                    "created_at": now,
                }),
            );
            (
                repair_uuid,
                new_commit,
                new_pub_id,
                new_review_id,
                new_attempt_id,
                corr_id,
            )
        };
        let _ = (
            new_commit,
            new_pub_id,
            new_review_id,
            new_attempt_id,
            corr_id,
        );
        self.repair_task_ids.push(repair_id);
        Ok(repair_id)
    }

    fn workflow_row(&self) -> Value {
        let db = self.db();
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        db.workflows[&self.workflow_id.to_string()].clone()
    }
}

fn build_real_git_provider(
    pub_cfg: &PublicationConfig,
    mem: MemoryProcessClient,
) -> GitRepositoryProvider {
    let executor = Box::new(ProcessCommandExecutor::new(CloningMemoryProcess::new(mem)));
    GitRepositoryProvider::new(pub_cfg.clone(), executor, None, None)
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
            "the reviewer can approve an implementation that awaits publication",
            |w: &mut World, _| {
                w.seed_approved_implementation();
                Ok(())
            },
        )
        .given(
            "the Jenkins double can fail the first build and pass the second",
            |w: &mut World, _| {
                w.merge_outcomes = VecDeque::from([
                    ScriptedMergeOutcome::VerificationFailure,
                    ScriptedMergeOutcome::Merged,
                ]);
                Ok(())
            },
        )
        .given(
            "the Jenkins double can fail the build",
            |w: &mut World, _| {
                w.merge_outcomes = VecDeque::from([ScriptedMergeOutcome::VerificationFailure]);
                Ok(())
            },
        )
        .given(
            "the repair worker can produce no source changes",
            |w: &mut World, _| {
                w.no_source_changes_prepared = true;
                Ok(())
            },
        )
        .given(
            "the Jenkins double can fail every build",
            |w: &mut World, _| {
                w.configured_budget = 2;
                w.delivery_store = Some(SagaDeliveryStore::new(w.db(), w.configured_budget));
                w.merge_outcomes = VecDeque::from([
                    ScriptedMergeOutcome::VerificationFailure,
                    ScriptedMergeOutcome::VerificationFailure,
                    ScriptedMergeOutcome::VerificationFailure,
                ]);
                Ok(())
            },
        )
        .given(
            "the merge provider can report a mutable merge conflict",
            |w: &mut World, _| {
                w.merge_outcomes = VecDeque::from([ScriptedMergeOutcome::MutableConflict]);
                Ok(())
            },
        )
        .when(
            "the publication worker ticks through the failed build and its repair",
            |w: &mut World, _| {
                // Attempt 1 fails verification during MergeWorker::process, queuing repair #1.
                w.run_next_merge(true)?;
                w.complete_queued_repair()?;
                // Coordinator advances phase for repair round; Attempt 2 succeeds and merges.
                w.run_next_merge(true)?;
                w.coordinator()
                    .run_once(2.0)
                    .map_err(|e| format!("coordinator final tick failed: {e}"))?;
                Ok(())
            },
        )
        .when(
            "the publication worker ticks through the repair attempt",
            |w: &mut World, _| {
                ensure(
                    w.no_source_changes_prepared,
                    "repair worker must be seeded before ticking repair attempt",
                )?;
                // Trigger initial delivery failure so repair child task #1 is queued.
                w.run_next_merge(true)?;
                let (repair_id, repair_review_id, attempt_id, base_rev, workspace_digest, corr_id) = {
                    let db_handle = w.db();
                    let mut db = db_handle.lock().unwrap_or_else(|p| p.into_inner());
                    let repair_id_str = db
                        .tasks
                        .iter()
                        .find(|(_, t)| t["status"].as_str() == Some("queued"))
                        .map(|(id, _)| id.clone())
                        .ok_or("expected queued repair task")?;
                    let repair_id = Uuid::parse_str(&repair_id_str).expect("uuid");
                    let attempt_id = Uuid::new_v4();
                    let review_id = Uuid::new_v4();
                    let base_rev = "b".repeat(40);
                    let workspace_digest = "9".repeat(64);
                    let corr_id = db.tasks[&repair_id_str]["correlation_id"].clone();
                    let published_at = db.now_iso();
                    if let Some(task) = db.tasks.get_mut(&repair_id_str) {
                        task["status"] = json!("awaiting_review");
                        task["attempt_phase"] = json!("stopped");
                        task["reservation_active"] = json!(false);
                        task["published_at"] = json!(published_at);
                        task["result_sha256"] = json!("3".repeat(64));
                        task["latest_attempt_id"] = json!(attempt_id.to_string());
                    }
                    let receipt_id = Uuid::new_v4().to_string();
                    db.receipts.insert(
                        receipt_id.clone(),
                        json!({
                            "receipt_id": receipt_id,
                            "task_id": repair_id_str,
                            "attempt_id": attempt_id.to_string(),
                        }),
                    );
                    db.reviews.insert(
                        review_id.to_string(),
                        json!({
                            "id": review_id.to_string(),
                            "review_id": review_id.to_string(),
                            "task_id": repair_id_str,
                            "attempt_id": attempt_id.to_string(),
                            "plan_decision_id": w.decision_id.to_string(),
                            "project_alias": "homelab",
                            "base_revision": base_rev,
                            "workspace_digest": workspace_digest,
                            "parent_result_sha256": "3".repeat(64),
                            "round": 1,
                            "stagnant_rounds": 0,
                            "infrastructure_retries": 0,
                            "policy": {
                                "version": "forge-repair-v1",
                                "max_rounds": 3,
                                "max_stagnant_rounds": 1,
                                "max_infrastructure_retries": 2,
                            },
                            "status": "pending",
                            "phase": "local",
                        }),
                    );
                    (
                        repair_id,
                        review_id,
                        attempt_id,
                        base_rev,
                        workspace_digest,
                        corr_id,
                    )
                };
                w.repair_task_ids.push(repair_id);
                let _ = (repair_review_id, attempt_id, corr_id);

                // Script exact MemoryProcessClient responses for real GitRepositoryProvider::prepare
                // culminating in empty stdout from `git diff --cached --name-only -z` (`publication_clients.rs:1324`).
                let mem = MemoryProcessClient::new();
                mem.push_exit(0, b"", b""); // git clone
                mem.push_exit(0, format!("{base_rev}\n").into_bytes(), b""); // rev-parse base (canonical)
                mem.push_exit(0, b"", b""); // git fetch
                mem.push_exit(0, format!("{base_rev}\n").into_bytes(), b""); // rev-parse base (repository)
                mem.push_exit(0, b"", b""); // git checkout --detach
                mem.push_exit(0, b"", b""); // git checkout -b
                mem.push_exit(0, b"", b""); // git add --all -- .
                mem.push_exit(0, b"", b""); // git diff --cached --name-only -z -> EMPTY => no_source_changes!

                let pub_cfg = w.pub_config.clone().expect("pub_cfg");
                let real_git = build_real_git_provider(&pub_cfg, mem.clone());
                let worker_git = build_real_git_provider(&pub_cfg, MemoryProcessClient::new());
                let cand_git = Box::new(build_real_git_provider(&pub_cfg, MemoryProcessClient::new()));

                let delivery_store = Arc::new(w.delivery_store.clone().expect("delivery store"));
                let snapshot_data = ReviewSnapshot {
                    files: vec![SnapshotFileData {
                        path: "README.md".to_string(),
                        kind: "file".to_string(),
                        data: b"unchanged\n".to_vec(),
                        executable: false,
                    }],
                    workspace_digest,
                };
                let review_cfg = ReviewConfig::new(
                    BTreeSet::from(["homelab".to_string()]),
                    Vec::new(),
                    json!([]),
                    pub_cfg.state_root(),
                    pub_cfg.worker.projects.iter().cloned().collect(),
                );
                let candidates = ReviewedCandidateProvider::new(
                    pub_cfg.state_root(),
                    json!([]),
                    json!([]),
                    "forge-sdlc-jenkins-v1".to_string(),
                    pub_cfg.worker.projects.iter().cloned().collect(),
                    cand_git,
                    None,
                );
                let reviewer = ReviewWorker::new(
                    review_cfg,
                    delivery_store.clone(),
                    Box::new(StaticSnapshotPort {
                        snapshot: snapshot_data.clone(),
                    }),
                    Box::new(real_git),
                    Box::new(NoopChecksPort),
                    candidates,
                    None,
                    None,
                    None,
                    None,
                    Arc::new(AtomicBool::new(false)),
                );

                let dummy_cand = ReviewedCandidateProvider::new(
                    pub_cfg.state_root(),
                    json!([]),
                    json!([]),
                    "forge-sdlc-jenkins-v1".to_string(),
                    pub_cfg.worker.projects.iter().cloned().collect(),
                    Box::new(build_real_git_provider(&pub_cfg, MemoryProcessClient::new())),
                    None,
                );
                let pull_requests = GitHubPullRequestClient::new(
                    pub_cfg.clone(),
                    Box::new(ProcessCommandExecutor::new(MemoryProcessClient::new())),
                );
                let mut pub_worker = PublicationWorker::new(
                    pub_cfg,
                    delivery_store,
                    Box::new(StaticSnapshotPort {
                        snapshot: snapshot_data,
                    }),
                    worker_git,
                    Box::new(NoopChecksPort),
                    pull_requests,
                    dummy_cand,
                );
                pub_worker.reviewer = Some(reviewer);

                let ran = pub_worker
                    .run_once()
                    .map_err(|e| format!("PublicationWorker::run_once failed: {e}"))?;
                ensure(ran, "PublicationWorker::run_once should process pending review")?;

                w.no_source_changes_proc = Some(mem);
                w.coordinator()
                    .run_once(2.0)
                    .map_err(|e| format!("coordinator escalate tick failed: {e}"))?;
                Ok(())
            },
        )
        .when(
            "the publication worker ticks through the repair budget",
            |w: &mut World, _| {
                // Round 1 fails -> repair #1 queued; Round 2 fails -> repair #2 queued;
                // Round 3 fails -> budget (2) exhausted -> Conflict -> merge_finish("handoff").
                for round_idx in 0..w.configured_budget {
                    w.run_next_merge(true)?;
                    w.complete_queued_repair()?;
                    let _ = round_idx;
                }
                w.run_next_merge(true)?;
                w.coordinator()
                    .run_once(3.0)
                    .map_err(|e| format!("coordinator budget tick failed: {e}"))?;
                Ok(())
            },
        )
        .when(
            "the merge worker processes the approved publication",
            |w: &mut World, _| {
                w.run_next_merge(false)?;
                w.coordinator()
                    .run_once(2.0)
                    .map_err(|e| format!("coordinator conflict tick failed: {e}"))?;
                Ok(())
            },
        )
        .then(
            "the event stream shows a CI failure checkpoint and a queued repair",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let ci_idx = db.events.iter().position(|e| {
                    e["kind"].as_str() == Some("checkpoint")
                        && e["payload"]["policy"].as_str() == Some("forge-native-delivery-repair-v1")
                        && e["payload"]["status"].as_str() == Some("repair")
                });
                let repair_idx = db.events.iter().position(|e| {
                    e["kind"].as_str() == Some("queued")
                        && e["payload"]["repair_for_task_id"].as_str()
                            == Some(&w.impl_task_id.to_string())
                });
                let merge_idx = db.events.iter().position(|e| {
                    e["kind"].as_str() == Some("checkpoint")
                        && e["payload"]["status"].as_str() == Some("merged")
                });
                let ordered = match (ci_idx, repair_idx, merge_idx) {
                    (Some(ci), Some(rep), Some(mrg)) => ci < rep && rep < mrg,
                    _ => false,
                };
                let corr_consistent = db
                    .events
                    .iter()
                    .all(|e| e["correlation_id"].as_str() == Some(&w.correlation_id))
                    && db
                        .tasks
                        .values()
                        .all(|t| t["correlation_id"].as_str() == Some(&w.correlation_id));
                ensure(
                    ordered && corr_consistent,
                    format!(
                        "expected ordered (CI failure -> queued repair -> merge completion) events and correlation continuity: indices=({ci_idx:?}, {repair_idx:?}, {merge_idx:?}), events={:?}",
                        db.events
                    ),
                )
            },
        )
        .then("the delivery is merged and verified", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let merged_action = db.actions.values().any(|a| {
                a["kind"].as_str() == Some("merge")
                    && a["status"].as_str() == Some("completed")
                    && a["finish_receipt"]["status"].as_str() == Some("merged")
            });
            let merged_event = db.events.iter().any(|e| {
                e["kind"].as_str() == Some("checkpoint")
                    && e["payload"]["status"].as_str() == Some("merged")
            });
            ensure(
                merged_action && merged_event,
                format!("expected merged action and checkpoint event: {:?}", db.actions),
            )
        })
        .then("the workflow is completed", |w: &mut World, _| {
            let wf = w.workflow_row();
            ensure(
                wf["phase"].as_str() == Some("completed"),
                format!("expected workflow phase completed, got {wf:?}"),
            )
        })
        .then(
            "the workflow escalates with cause no source changes",
            |w: &mut World, _| {
                let proc_double = w
                    .no_source_changes_proc
                    .as_ref()
                    .ok_or("no_source_changes process double missing")?;
                let hit_diff_cached = proc_double.recorded_requests().iter().any(|req| {
                    req.argv
                        .windows(4)
                        .any(|w| w == ["diff", "--cached", "--name-only", "-z"])
                });
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let review_handoff = db.reviews.values().any(|r| {
                    r["status"].as_str() == Some("handoff")
                        && r["reason"].as_str() == Some("no_source_changes")
                });
                let wf = &db.workflows[&w.workflow_id.to_string()];
                ensure(
                    hit_diff_cached
                        && review_handoff
                        && wf["enabled"].as_bool() == Some(false)
                        && wf["phase"].as_str() == Some("escalated")
                        && wf["escalation_reason"].as_str() == Some("no_source_changes"),
                    format!("no_source_changes assertions failed: hit_diff={hit_diff_cached} review={review_handoff} wf={wf:?}"),
                )
            },
        )
        .then("no further repair is queued", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let open_or_second_repair = db.tasks.values().any(|t| {
                let id_str = t["id"].as_str().unwrap_or("");
                id_str != w.impl_task_id.to_string()
                    && id_str != w.root_task_id.to_string()
                    && !w.repair_task_ids.iter().any(|id| id.to_string() == id_str)
            });
            ensure(
                w.repair_task_ids.len() == 1 && !open_or_second_repair,
                format!("unexpected extra repair tasks: {:?}", db.tasks),
            )
        })
        .then(
            "the merge finishes as handoff and the workflow escalates with budget exhausted",
            |w: &mut World, _| {
                let merge_id = w.last_merge_id.ok_or("missing final merge_id")?.to_string();
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let final_merge = &db.actions[&merge_id];
                let wf = &db.workflows[&w.workflow_id.to_string()];
                ensure(
                    final_merge["status"].as_str() == Some("handoff")
                        && final_merge["finish_receipt"]["status"].as_str() == Some("handoff")
                        && wf["enabled"].as_bool() == Some(false)
                        && wf["phase"].as_str() == Some("escalated")
                        && wf["escalation_cause"].as_str() == Some("budget_exhausted"),
                    format!("expected handoff + budget_exhausted escalation: merge={final_merge:?} wf={wf:?}"),
                )
            },
        )
        .then(
            "the number of repair attempts equals the configured budget",
            |w: &mut World, _| {
                let attempts = w
                    .delivery_store
                    .as_ref()
                    .ok_or("missing delivery store")?
                    .repair_attempts();
                ensure(
                    attempts == w.configured_budget && w.repair_task_ids.len() == w.configured_budget,
                    format!(
                        "expected {} repair attempts, got attempts={} tasks={}",
                        w.configured_budget,
                        attempts,
                        w.repair_task_ids.len()
                    ),
                )
            },
        )
        .then(
            "the merge finishes as needs reconcile and the workflow escalates without silent merge",
            |w: &mut World, _| {
                let merge_id = w.last_merge_id.ok_or("missing merge_id")?.to_string();
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let merge_row = &db.actions[&merge_id];
                let wf = &db.workflows[&w.workflow_id.to_string()];
                let any_merged = db
                    .events
                    .iter()
                    .any(|e| e["payload"]["status"].as_str() == Some("merged"));
                ensure(
                    merge_row["status"].as_str() == Some("needs_reconcile")
                        && merge_row["finish_receipt"]["status"].as_str() == Some("needs_reconcile")
                        && wf["enabled"].as_bool() == Some(false)
                        && wf["phase"].as_str() == Some("escalated")
                        && !any_merged,
                    format!("expected needs_reconcile escalation without merge: merge={merge_row:?} wf={wf:?}"),
                )
            },
        )
        .then(
            "no automatic repair or retry is queued past the conflict",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let queued_repairs = db
                    .tasks
                    .values()
                    .filter(|t| t["status"].as_str() == Some("queued"))
                    .count();
                let merge_actions = db
                    .actions
                    .values()
                    .filter(|a| a["kind"].as_str() == Some("merge"))
                    .count();
                ensure(
                    queued_repairs == 0 && w.repair_task_ids.is_empty() && merge_actions == 1,
                    format!("expected zero repairs/retries after conflict, got queued={queued_repairs} merges={merge_actions}"),
                )
            },
        )
}

#[test]
fn saga_publication_repair_feature() {
    let parsed = parse(FEATURE).expect("saga_publication_repair.feature parses cleanly");
    let voice_violations = check_voice(&parsed);
    assert!(
        voice_violations.is_empty(),
        "voice check failed on saga_publication_repair.feature: {voice_violations:?}"
    );
    assert_eq!(parsed.scenarios.len(), 4);

    let report = verify(FEATURE, &steps()).expect("all 4 publication repair scenarios pass");
    assert_eq!(report.scenarios, 4);
}
