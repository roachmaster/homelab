//! Layer 3 voice-checked BDD bindings for `features/saga_publication_repair.feature`
//! over real `MergeWorker`, `PublicationWorker`, `ReviewWorker`, `GitRepositoryProvider`,
//! `ProcessCommandExecutor<MemoryProcessClient>`, `WorkflowStore`, and `WorkflowCoordinator`,
//! sharing `saga_harness::SagaDb`.

use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ExitStatus, ProcessError, ProcessRequest, ProcessResponse};
use forge_core::io_client::IoClient;
use forge_scene::bdd::{check_voice, ensure, parse, verify, Steps};
use forge_work::execution_policy::sha256_canonical;
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::publication::delivery_stores::{
    MergeStorePort, NativeMergeFailureError, RequireLease,
};
use forge_work::publication::merge::{
    MergeProviderPort, MergeRepairPort, MergeSourceSyncPort, MergeWorker,
};
use forge_work::publication::publication::{PublicationClaimPort, PublicationWorker};
use forge_work::publication::publication_clients::{
    GitHubPullRequestClient, GitRepositoryProvider, ProcessCommandExecutor, ProviderError,
    PublicationError,
};
use forge_work::publication::publication_config::PublicationConfig;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_events::escalation_cause;
use forge_work::workflow::{CoordinatorConfig, WorkflowCoordinator, WorkflowStore};
use forge_work::workflow_policy::{CatalogProfile, ProjectWorkflowPolicy, WorkflowCatalog};
#[path = "publication_fixtures/config.rs"]
mod publication_config;
use forge_work::worker::review_candidate::ReviewedCandidateProvider;
use forge_work::worker::review_ports::{
    ChecksPort, ReviewError, ReviewSnapshot, ReviewStorePort, SnapshotFileData, SnapshotPort,
    StoreFailure, VerificationFailure, VerificationReportData,
};
use forge_work::worker::review_worker::{ReviewConfig, ReviewWorker};
use publication_config::build_worker_and_pub_config;
use serde_json::{json, Value};
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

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

#[path = "saga_publication_repair/store_ports.rs"]
mod store_ports;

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

#[path = "saga_publication_repair/bindings.rs"]
mod bindings;
use bindings::steps;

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
