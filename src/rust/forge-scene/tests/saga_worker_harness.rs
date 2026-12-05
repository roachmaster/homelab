//! Shared in-memory native worker harness over `saga_harness::SharedDb`.
//!
//! Drives the real `forge_work_worker::worker::CodingWorker` (constructed
//! through `CodingWorkerFactory::new` + `create()`), real `SystemdSupervisor`
//! (over scripted `ProcessCommandPort` + RAII cgroup root), and real
//! `ProviderCooldown` (over `ManualClock` + RAII state root) against the
//! EXACT same `SagaDb` that `WorkflowStore`, `WorkflowCoordinator`, and
//! `WorkApiService` read and write.

#![allow(dead_code)]

#[path = "saga_harness.rs"]
pub mod saga_harness;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use forge_core::io_client::IoClient;
use forge_work::work_actors::{Actor, ActorKind, Cause};
use forge_work::work_events::EventKind;
use forge_work_worker::config::{parse_config, WorkerConfig};
use forge_work_worker::cooldown::{CooldownClock, ProviderCooldown};
use forge_work_worker::error::WorkerError;
use forge_work_worker::lease::Lease;
use forge_work_worker::ports_runtime::{
    ProcessCommandPort, RunnerPort, SupervisorPort, WorkspacePort,
};
use forge_work_worker::ports_store::{ExecutionContextPort, ReconcilerPort, WorkerStorePort};
use forge_work_worker::ports_worker::CooldownPort;
use forge_work_worker::process_exec::{ProcessOutput, ProcessRequest};
use forge_work_worker::quota::quota_diagnostic;
use forge_work_worker::runner::{InvocationContexts, RunCallbacks, StopFlag};
use forge_work_worker::supervisor::{unit_name, SystemdSupervisor};
use forge_work_worker::types::{
    AdvertisedProfile, AdvertisedProject, CliOutcome, NativeDeliveryContext, PublishReceipt,
    PublishResult, RecoveryLease, RenewDeadline, RenewStatus, ResultManifest, StopProof,
};
use forge_work_worker::worker::{validate_lease, CodingWorker, CodingWorkerFactory, StoreHandles};
use forge_work_worker::workspace::WorkspaceLease;
use saga_harness::{lock_db, record_event, SagaDb, SharedDb};
use serde_json::{json, Value};
use uuid::Uuid;

/// RAII temporary directory under the canonical system temp directory.
/// Its `0o700` mode and the configured temp root must satisfy the provider
/// state store's ownership and ancestor checks.
pub struct SafeTempDir {
    path: PathBuf,
}

impl SafeTempDir {
    pub fn new(prefix: &str) -> Result<Self, String> {
        let base = std::env::temp_dir()
            .canonicalize()
            .map_err(|e| format!("canonicalize temp root: {e}"))?;
        let path = base.join(format!("{prefix}-{}", Uuid::new_v4().simple()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| format!("create temp dir {}: {e}", path.display()))?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn subdir(&self, name: &str) -> Result<PathBuf, String> {
        let dir = self.path.join(name);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("create subdir {}: {e}", dir.display()))?;
        Ok(dir)
    }
}

impl Drop for SafeTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Deterministic clock feeding both `CodingWorkerFactory.clock` and
/// `ProviderCooldown::with_clock`.
#[derive(Clone)]
pub struct ManualClock {
    now: Arc<Mutex<f64>>,
}

impl ManualClock {
    pub fn new(start_seconds: f64) -> Self {
        Self {
            now: Arc::new(Mutex::new(start_seconds)),
        }
    }

    pub fn now(&self) -> f64 {
        *self.now.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn advance(&self, delta_seconds: f64) {
        let mut guard = self.now.lock().unwrap_or_else(|p| p.into_inner());
        *guard += delta_seconds;
    }

    pub fn as_clock(&self) -> CooldownClock {
        let shared = Arc::clone(&self.now);
        Arc::new(move || *shared.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

/// Specification of one profile in a saga `WorkerConfig`.
#[derive(Clone, Debug)]
pub struct ProfileSpec {
    pub alias: String,
    pub backend: String,
    pub model: String,
    pub modes: Vec<String>,
    pub backup_models: Vec<String>,
    pub branch: Option<String>,
}

impl ProfileSpec {
    pub fn codex_author() -> Self {
        Self {
            alias: "codex-author".to_string(),
            backend: "codex".to_string(),
            model: "gpt-5".to_string(),
            modes: vec!["plan".into(), "implement".into(), "review".into()],
            backup_models: Vec::new(),
            branch: Some("feature/codex".to_string()),
        }
    }

    pub fn agy_author_with_backup(primary_model: &str, backup_model: &str) -> Self {
        Self {
            alias: "agy-author".to_string(),
            backend: "antigravity".to_string(),
            model: primary_model.to_string(),
            modes: vec!["plan".into(), "implement".into()],
            backup_models: vec![backup_model.to_string()],
            branch: None,
        }
    }

    pub fn codex_reviewer() -> Self {
        Self {
            alias: "codex-reviewer".to_string(),
            backend: "codex".to_string(),
            model: "gpt-5".to_string(),
            modes: vec!["review".into()],
            backup_models: Vec::new(),
            branch: None,
        }
    }
}

/// Build a validated `WorkerConfig` rooted inside `root` (`SafeTempDir`) with
/// distinct `state_root`, `workspace_root`, and `projects/homelab` paths so
/// `parse_config` / `validated_copy` and `ProviderCooldown` accept it cleanly.
pub fn saga_worker_config(
    root: &SafeTempDir,
    worker_id: &str,
    owner: &str,
    project_alias: &str,
    profiles: &[ProfileSpec],
) -> Result<WorkerConfig, String> {
    let state_root = root.subdir(&format!("state-{worker_id}"))?;
    let workspace_root = root.subdir(&format!("workspaces-{worker_id}"))?;
    let projects_root = root.subdir(&format!("projects-{worker_id}"))?;
    let project_dir = projects_root.join(project_alias);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&project_dir)
        .map_err(|e| format!("create project dir: {e}"))?;

    let mut profiles_map = serde_json::Map::new();
    let mut binaries_map = serde_json::Map::new();
    for spec in profiles {
        let mut entry = json!({
            "backend": spec.backend,
            "model": spec.model,
            "modes": spec.modes,
            "execution_enabled": true,
            "backup_models": spec.backup_models,
        });
        if let Some(branch) = &spec.branch {
            entry["branch"] = json!(branch);
        }
        profiles_map.insert(spec.alias.clone(), entry);
        binaries_map
            .entry(spec.backend.clone())
            .or_insert_with(|| json!(format!("/usr/local/bin/{}", spec.backend)));
    }

    let raw = json!({
        "worker_id": worker_id,
        "owner": owner,
        "database": {
            "host": "/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "forge_coding_worker",
        },
        "account": {
            "user": "forgeqa",
            "uid": 1001,
            "gid": 1001,
            "home": "/home/forgeqa",
        },
        "workspace_root": workspace_root.to_string_lossy(),
        "state_root": state_root.to_string_lossy(),
        "projects": {
            project_alias: project_dir.to_string_lossy(),
        },
        "profiles": profiles_map,
        "binaries": binaries_map,
        "allow_implement": true,
        "resource_profile": "forge-coding-v10",
    });
    parse_config(&raw).map_err(|e| format!("parse_config: {e}"))
}

/// Exact v2 pinned recipe document that `forge_work_worker::config::verify_recipe`
/// verifies against `config`.
pub fn pinned_recipe_for(
    config: &WorkerConfig,
    profile_alias: &str,
    model: Option<&str>,
    mode: &str,
) -> Result<Value, String> {
    let profile = config
        .profile(profile_alias)
        .ok_or_else(|| format!("unknown profile {profile_alias}"))?;
    let selected_model = model.unwrap_or(&profile.model);
    Ok(json!({
        "version": 2,
        "backend": profile.backend,
        "model": selected_model,
        "resource_profile": config.resource_profile,
        "mode": mode,
        "generation_token_limit": Value::Null,
        "policy_digest": config.policy_digest(),
    }))
}

/// Helper to build a valid stopped `StopProof` for a `Lease`.
pub fn stopped_proof(lease: &Lease) -> StopProof {
    StopProof {
        unit_name: lease.unit_name.clone(),
        scope_stopped: true,
        source: "systemd".to_string(),
        checked_at: "2026-11-27T23:59:00.000000Z".to_string(),
    }
}

/// Helper to build an unstopped `StopProof` for a `Lease`.
pub fn unstopped_proof(lease: &Lease) -> StopProof {
    StopProof {
        unit_name: lease.unit_name.clone(),
        scope_stopped: false,
        source: "systemd".to_string(),
        checked_at: "2026-11-27T23:59:00.000000Z".to_string(),
    }
}

/// Per-unit state for `ScriptedSupervisorExec` feeding the real `SystemdSupervisor`.
#[derive(Clone, Debug)]
struct UnitExecState {
    active_state: String,
    main_pid: u32,
}

#[derive(Default)]
struct SupervisorExecInner {
    units: BTreeMap<String, UnitExecState>,
    auto_stop_on_stop_cmd: bool,
    recorded_commands: Vec<Vec<String>>,
    cgroup_root: PathBuf,
}

/// Scripted process-exec `IoClient` wrapped in `ProcessCommandPort` and fed into
/// the REAL `forge_work_worker::supervisor::SystemdSupervisor`.
#[derive(Clone)]
pub struct ScriptedSupervisorExec {
    inner: Arc<Mutex<SupervisorExecInner>>,
}

impl ScriptedSupervisorExec {
    pub fn new(cgroup_root: PathBuf) -> Self {
        Self {
            inner: Arc::new(Mutex::new(SupervisorExecInner {
                units: BTreeMap::new(),
                auto_stop_on_stop_cmd: true,
                recorded_commands: Vec::new(),
                cgroup_root,
            })),
        }
    }

    pub fn cgroup_root(&self) -> PathBuf {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .cgroup_root
            .clone()
    }

    /// Control whether `systemctl stop <unit>.service` automatically transitions
    /// the unit to `inactive` / `MainPID=0` / empty cgroup. Set to `false` to
    /// simulate a stubborn live PID across tick 1 of reconciliation.
    pub fn set_auto_stop(&self, enabled: bool) {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .auto_stop_on_stop_cmd = enabled;
    }

    /// Mark `unit` as live with `pid` and a populated cgroup file so the real
    /// `SystemdSupervisor::proof()` / `stop()` returns `scope_stopped = false`.
    pub fn set_unit_live(&self, unit: &str, pid: u32) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let service = format!("{unit}.service");
        inner.units.insert(
            service.clone(),
            UnitExecState {
                active_state: "active".to_string(),
                main_pid: pid,
            },
        );
        let cgroup_dir = inner.cgroup_root.join("system.slice").join(&service);
        std::fs::create_dir_all(&cgroup_dir)
            .map_err(|e| format!("create cgroup dir {}: {e}", cgroup_dir.display()))?;
        std::fs::write(cgroup_dir.join("cgroup.events"), "populated 1\nfrozen 0\n")
            .map_err(|e| format!("write cgroup.events: {e}"))?;
        Ok(())
    }

    /// Mark `unit` as stopped (`inactive`, `MainPID=0`, `populated 0`) so the
    /// real `SystemdSupervisor::proof()` / `stop()` returns `scope_stopped = true`.
    pub fn set_unit_stopped(&self, unit: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let service = format!("{unit}.service");
        inner.units.insert(
            service.clone(),
            UnitExecState {
                active_state: "inactive".to_string(),
                main_pid: 0,
            },
        );
        let cgroup_dir = inner.cgroup_root.join("system.slice").join(&service);
        if cgroup_dir.exists() {
            std::fs::write(cgroup_dir.join("cgroup.events"), "populated 0\nfrozen 0\n")
                .map_err(|e| format!("write cgroup.events: {e}"))?;
        }
        Ok(())
    }

    pub fn recorded_commands(&self) -> Vec<Vec<String>> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded_commands
            .clone()
    }
}

impl IoClient for ScriptedSupervisorExec {
    type Request = ProcessRequest;
    type Response = ProcessOutput;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.recorded_commands.push(request.argv.clone());

        let args = request.argv.as_slice();
        let systemctl_pos = args.iter().position(|a| a.ends_with("systemctl"));
        let Some(pos) = systemctl_pos else {
            return Ok(ProcessOutput {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        };
        let sub = args.get(pos + 1).map(String::as_str).unwrap_or("");
        let service = args.get(pos + 2).map(String::as_str).unwrap_or("");

        match sub {
            "stop" => {
                if inner.auto_stop_on_stop_cmd {
                    inner.units.insert(
                        service.to_string(),
                        UnitExecState {
                            active_state: "inactive".to_string(),
                            main_pid: 0,
                        },
                    );
                    let cgroup_dir = inner.cgroup_root.join("system.slice").join(service);
                    if cgroup_dir.exists() {
                        let _ = std::fs::write(
                            cgroup_dir.join("cgroup.events"),
                            "populated 0\nfrozen 0\n",
                        );
                    }
                }
                Ok(ProcessOutput {
                    exit_code: 0,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            }
            "show" => {
                let state = inner
                    .units
                    .get(service)
                    .cloned()
                    .unwrap_or_else(|| UnitExecState {
                        active_state: "inactive".to_string(),
                        main_pid: 0,
                    });
                let sub_state = if state.active_state == "active" {
                    "running"
                } else {
                    "dead"
                };
                let body = format!(
                    "LoadState=loaded\nActiveState={}\nSubState={sub_state}\nMainPID={}\nControlGroup=/system.slice/{service}\n",
                    state.active_state, state.main_pid
                );
                Ok(ProcessOutput {
                    exit_code: 0,
                    stdout: body.into_bytes(),
                    stderr: Vec::new(),
                })
            }
            _ => Ok(ProcessOutput {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            }),
        }
    }
}

/// Leak-counted in-memory `WorkspacePort` over an RAII directory under
/// `workspace_root`. Returns `WorkspaceLease` with `source_repository: None`
/// and `execution_branch: None` so `WorkspaceLease::digest()` runs its real
/// SHA-256 directory walk without invoking `/usr/bin/git`.
#[derive(Clone)]
pub struct WorkspaceTracker {
    inner: Arc<Mutex<WorkspaceTrackerInner>>,
}

struct WorkspaceTrackerInner {
    workspace_root: PathBuf,
    project_alias: String,
    base_revision: String,
    active: BTreeSet<PathBuf>,
    acquire_count: usize,
    inspect_count: usize,
    release_count: usize,
}

impl WorkspaceTracker {
    pub fn new(workspace_root: PathBuf, project_alias: &str, base_revision: &str) -> Self {
        Self {
            inner: Arc::new(Mutex::new(WorkspaceTrackerInner {
                workspace_root,
                project_alias: project_alias.to_string(),
                base_revision: base_revision.to_string(),
                active: BTreeSet::new(),
                acquire_count: 0,
                inspect_count: 0,
                release_count: 0,
            })),
        }
    }

    pub fn active_leases(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active
            .len()
    }

    pub fn acquire_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .acquire_count
    }

    pub fn inspect_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .inspect_count
    }

    pub fn release_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .release_count
    }

    fn ensure_workspace_dir(root: &Path, task_id: &str) -> Result<PathBuf, WorkerError> {
        let dir = root.join(task_id);
        std::fs::create_dir_all(&dir)
            .map_err(|e| WorkerError::Protocol(format!("create memory workspace dir: {e}")))?;
        let marker = dir.join("workspace.txt");
        if !marker.exists() {
            std::fs::write(&marker, format!("task={task_id}\n"))
                .map_err(|e| WorkerError::Protocol(format!("seed memory workspace file: {e}")))?;
        }
        Ok(dir)
    }
}

pub struct MemoryWorkspace {
    tracker: WorkspaceTracker,
}

impl MemoryWorkspace {
    pub fn new(tracker: WorkspaceTracker) -> Self {
        Self { tracker }
    }
}

impl WorkspacePort for MemoryWorkspace {
    fn prepare(&mut self) -> Result<(), WorkerError> {
        let root = self
            .tracker
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workspace_root
            .clone();
        std::fs::create_dir_all(&root)
            .map_err(|e| WorkerError::Protocol(format!("prepare workspace root: {e}")))
    }

    fn projects(&mut self) -> Vec<(String, Option<String>)> {
        let inner = self.tracker.inner.lock().unwrap_or_else(|p| p.into_inner());
        vec![(
            inner.project_alias.clone(),
            Some(inner.base_revision.clone()),
        )]
    }

    fn acquire(&mut self, lease: &Lease) -> Result<WorkspaceLease, WorkerError> {
        let mut inner = self.tracker.inner.lock().unwrap_or_else(|p| p.into_inner());
        let dir = WorkspaceTracker::ensure_workspace_dir(&inner.workspace_root, &lease.task_id)?;
        inner.active.insert(dir.clone());
        inner.acquire_count += 1;
        Ok(WorkspaceLease {
            path: dir.clone(),
            repository: dir.clone(),
            git_directory: dir.join(".git"),
            task_id: lease.task_id.clone(),
            base_revision: lease.base_revision.clone(),
            source_repository: None,
            execution_branch: None,
        })
    }

    fn inspect(&mut self, lease: &RecoveryLease) -> Result<WorkspaceLease, WorkerError> {
        let mut inner = self.tracker.inner.lock().unwrap_or_else(|p| p.into_inner());
        let dir = WorkspaceTracker::ensure_workspace_dir(&inner.workspace_root, &lease.task_id)?;
        inner.active.insert(dir.clone());
        inner.inspect_count += 1;
        Ok(WorkspaceLease {
            path: dir.clone(),
            repository: dir.clone(),
            git_directory: dir.join(".git"),
            task_id: lease.task_id.clone(),
            base_revision: lease.base_revision.clone(),
            source_repository: None,
            execution_branch: None,
        })
    }

    fn release(&mut self, workspace: &WorkspaceLease) -> Result<(), WorkerError> {
        let mut inner = self.tracker.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.active.remove(&workspace.path);
        inner.release_count += 1;
        Ok(())
    }
}

/// Scripted action executed when `ScriptedRunner::run` is called.
pub type RunnerAction = Box<
    dyn FnMut(
            &Lease,
            &WorkspaceLease,
            &StopFlag,
            &InvocationContexts,
        ) -> Result<CliOutcome, WorkerError>
        + Send,
>;

#[derive(Clone, Default)]
pub struct RunnerScript {
    steps: Arc<Mutex<VecDeque<RunnerAction>>>,
    invocations: Arc<Mutex<Vec<Lease>>>,
}

impl RunnerScript {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, action: RunnerAction) {
        self.steps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(action);
    }

    pub fn push_succeed(&self, reply_text: &str, summary: &str) {
        let reply = reply_text.to_string();
        let summary = summary.to_string();
        self.push(Box::new(move |lease, _ws, _stop, _ctx| {
            Ok(CliOutcome {
                status: "awaiting_review".to_string(),
                text: reply.clone(),
                conversation_id: None,
                usage: None,
                summary: summary.clone(),
                stop_proof: stopped_proof(lease),
                fresh_session: true,
                quota_diagnostic: None,
            })
        }));
    }

    /// Push a quota-exhausted run whose `quota_diagnostic` is produced by the
    /// real `forge_work_worker::quota::quota_diagnostic(provider_error)` parser.
    pub fn push_quota_blocked(&self, provider_error: &str) {
        let diag = quota_diagnostic(provider_error)
            .expect("provider_error must classify as a valid quota diagnostic");
        self.push(Box::new(move |lease, _ws, _stop, _ctx| {
            Ok(CliOutcome {
                status: "quota_blocked".to_string(),
                text: String::new(),
                conversation_id: None,
                usage: None,
                summary: "Provider quota exhausted.".to_string(),
                stop_proof: stopped_proof(lease),
                fresh_session: true,
                quota_diagnostic: Some(diag.clone()),
            })
        }));
    }

    pub fn push_blocked_permission(&self, summary: &str) {
        let summary = summary.to_string();
        self.push(Box::new(move |lease, _ws, _stop, _ctx| {
            Ok(CliOutcome {
                status: "blocked_permission".to_string(),
                text: String::new(),
                conversation_id: None,
                usage: None,
                summary: summary.clone(),
                stop_proof: stopped_proof(lease),
                fresh_session: true,
                quota_diagnostic: None,
            })
        }));
    }

    pub fn push_blocked_auth(&self, summary: &str) {
        let summary = summary.to_string();
        self.push(Box::new(move |lease, _ws, _stop, _ctx| {
            Ok(CliOutcome {
                status: "blocked_auth".to_string(),
                text: String::new(),
                conversation_id: None,
                usage: None,
                summary: summary.clone(),
                stop_proof: stopped_proof(lease),
                fresh_session: true,
                quota_diagnostic: None,
            })
        }));
    }

    pub fn push_fatal_error(&self, summary: &str) {
        let summary = summary.to_string();
        self.push(Box::new(move |_lease, _ws, _stop, _ctx| {
            Err(WorkerError::execution("failed", summary.clone()))
        }));
    }

    pub fn invocations(&self) -> Vec<Lease> {
        self.invocations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

pub struct ScriptedRunner {
    script: RunnerScript,
}

impl ScriptedRunner {
    pub fn new(script: RunnerScript) -> Self {
        Self { script }
    }
}

impl RunnerPort for ScriptedRunner {
    fn prepare(&mut self) -> Result<(), WorkerError> {
        Ok(())
    }

    fn run(
        &mut self,
        lease: &Lease,
        workspace: &WorkspaceLease,
        _callbacks: RunCallbacks,
        stop: &StopFlag,
        contexts: &InvocationContexts,
    ) -> Result<CliOutcome, WorkerError> {
        self.script
            .invocations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(lease.clone());
        let mut action = self
            .script
            .steps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front()
            .ok_or_else(|| {
                WorkerError::Protocol(format!(
                    "ScriptedRunner exhausted for task {} attempt {}",
                    lease.task_id, lease.attempt_id
                ))
            })?;
        action(lease, workspace, stop, contexts)
    }
}

/// Shared worker/reconciler/context store backed directly by `saga_harness::SharedDb`.
/// Every mutation snapshots `SagaDb` before mutating and rolls back on error,
/// validates attempt tokens, enforces `EventKind::requires_cause()`, and keeps
/// `db.readiness`, `db.tasks`, `db.attempts`, `db.receipts`, and `db.events` in
/// exact schema lockstep with `SagaTx`.
#[derive(Clone)]
pub struct SagaWorkerStore {
    db: SharedDb,
    config: WorkerConfig,
    advertised: Arc<Mutex<Vec<AdvertisedProfile>>>,
}

impl SagaWorkerStore {
    pub fn new(db: SharedDb, config: WorkerConfig) -> Self {
        Self {
            db,
            config,
            advertised: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn store_handles(&self) -> StoreHandles {
        StoreHandles {
            worker: Box::new(self.clone()),
            renew: Box::new(self.clone()),
            progress: Box::new(self.clone()),
            contexts: Box::new(self.clone()),
            reconciler: Box::new(self.clone()),
        }
    }

    fn verify_token(db: &SagaDb, lease: &Lease) -> Result<(), WorkerError> {
        let Some(attempt) = db.attempts.get(&lease.attempt_id) else {
            return Err(WorkerError::Protocol(format!(
                "unknown attempt {}",
                lease.attempt_id
            )));
        };
        if attempt["attempt_token"].as_str() != Some(lease.attempt_token.as_str())
            || attempt["task_id"].as_str() != Some(lease.task_id.as_str())
        {
            return Err(WorkerError::Protocol(format!(
                "attempt token mismatch for {}",
                lease.attempt_id
            )));
        }
        Ok(())
    }

    fn resolve_recipe(
        &self,
        task: &Value,
        profile_alias: &str,
        mode: &str,
    ) -> Result<Value, WorkerError> {
        if let Some(recipe) = task.get("pinned_recipe").filter(|v| v.is_object()) {
            return Ok(recipe.clone());
        }
        let model = task.get("model").and_then(Value::as_str);
        pinned_recipe_for(&self.config, profile_alias, model, mode).map_err(WorkerError::Protocol)
    }

    fn profile_model_advertised(&self, profile_alias: &str, model: &str, mode: &str) -> bool {
        let advertised = self.advertised.lock().unwrap_or_else(|p| p.into_inner());
        if advertised.is_empty() {
            return true;
        }
        advertised.iter().any(|p| {
            p.alias == profile_alias && p.model == model && p.modes.iter().any(|m| m == mode)
        })
    }
}

fn default_cause_for_outcome(
    outcome: &str,
    failure_cause: Option<&str>,
    summary: &str,
) -> Option<&'static str> {
    if let Some(raw) = failure_cause {
        if let Some(cause) = Cause::parse(raw) {
            return Some(cause.as_str());
        }
    }
    match outcome {
        "failed" => Some("agent_failed"),
        "cancelled" => Some("operator_request"),
        "needs_reconcile" => {
            if summary.to_ascii_lowercase().contains("deadline") {
                Some("deadline_exceeded")
            } else if summary.to_ascii_lowercase().contains("lease") {
                Some("lease_lost")
            } else {
                Some("scope_stopped")
            }
        }
        "quota_blocked" => Some("provider_quota_exhausted"),
        "blocked_permission" => Some("permission_required"),
        "blocked_auth" => Some("auth_expired"),
        _ => None,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    // Simple deterministic hex digest using forge-work's canonical helper via json.
    let digest =
        forge_work::execution_policy::sha256_canonical(&json!(String::from_utf8_lossy(bytes)));
    let _ = write!(&mut out, "{digest}");
    out
}

fn parse_uuid_field(row: &Value, key: &str) -> Option<String> {
    row.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl WorkerStorePort for SagaWorkerStore {
    fn advertise(
        &mut self,
        worker_id: &str,
        incarnation: &str,
        projects: &[AdvertisedProject],
        profiles: &[AdvertisedProfile],
        policy_digest: &str,
    ) -> Result<(), WorkerError> {
        *self.advertised.lock().unwrap_or_else(|p| p.into_inner()) = profiles.to_vec();
        let mut db = lock_db(&self.db);
        db.readiness
            .retain(|row| row.get("worker_id").and_then(Value::as_str) != Some(worker_id));
        let project_names: Vec<String> = projects.iter().map(|p| p.alias.clone()).collect();
        let profile_docs: Vec<Value> = profiles
            .iter()
            .map(|p| {
                json!({
                    "alias": p.alias,
                    "backend": p.backend,
                    "model": p.model,
                    "modes": p.modes,
                })
            })
            .collect();
        db.readiness.push(json!({
            "worker_id": worker_id,
            "incarnation": incarnation,
            "policy_digest": policy_digest,
            "projects": project_names,
            "profiles": profile_docs,
        }));
        Ok(())
    }

    fn claim(
        &mut self,
        worker_id: &str,
        incarnation: &str,
        allowed_profiles: &[String],
    ) -> Result<Option<Lease>, WorkerError> {
        let mut db = lock_db(&self.db);
        let snapshot = db.clone();
        let result = (|| -> Result<Option<Lease>, WorkerError> {
            let mut candidate_key: Option<(String, Value)> = None;
            for (task_key, row) in &db.tasks {
                if row["status"].as_str() != Some("queued") {
                    continue;
                }
                let profile_alias = row["agent_profile"].as_str().unwrap_or("");
                if !allowed_profiles.iter().any(|p| p == profile_alias) {
                    continue;
                }
                let mode = row["mode"].as_str().unwrap_or("plan");
                let recipe = match self.resolve_recipe(row, profile_alias, mode) {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                let model = recipe["model"].as_str().unwrap_or("");
                if !self.profile_model_advertised(profile_alias, model, mode) {
                    continue;
                }
                candidate_key = Some((task_key.clone(), recipe));
                break;
            }
            let Some((task_key, recipe)) = candidate_key else {
                return Ok(None);
            };
            let task = db.tasks[&task_key].clone();
            let task_id_str = task
                .get("task_id")
                .or_else(|| task.get("id"))
                .and_then(Value::as_str)
                .unwrap_or(&task_key)
                .to_string();
            let task_uuid = Uuid::parse_str(&task_id_str)
                .map_err(|_| WorkerError::Protocol(format!("non-UUID task_id {task_id_str}")))?;
            let project_alias = task["project_alias"]
                .as_str()
                .unwrap_or("homelab")
                .to_string();
            let base_revision = task["base_revision"]
                .as_str()
                .unwrap_or("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                .to_string();
            let mode = task["mode"].as_str().unwrap_or("plan").to_string();
            let agent_profile = task["agent_profile"]
                .as_str()
                .unwrap_or("codex-author")
                .to_string();
            let prompt = task["prompt"]
                .as_str()
                .unwrap_or("Execute task")
                .to_string();
            let acceptance_criteria = task["acceptance_criteria"]
                .as_str()
                .unwrap_or("All gates pass")
                .to_string();
            let task_kind = task["task_kind"].as_str().unwrap_or("feature").to_string();
            let defect = task.get("defect").cloned().filter(|v| !v.is_null());

            let attempt_uuid = Uuid::new_v4();
            let attempt_id = attempt_uuid.to_string();
            let attempt_token = Uuid::new_v4().to_string();
            let unit = unit_name(&attempt_id)?;
            let now = db.now_iso();
            let current_rev = task["revision"].as_i64().unwrap_or(1);
            let new_rev = current_rev + 1;
            let prior_attempts = db
                .attempts
                .values()
                .filter(|a| a["task_id"].as_str() == Some(task_id_str.as_str()))
                .count() as i64;
            let attempt_no = prior_attempts + 1;

            let lease = Lease {
                task_id: task_id_str.clone(),
                project_alias: project_alias.clone(),
                base_revision: base_revision.clone(),
                mode: mode.clone(),
                agent_profile: agent_profile.clone(),
                prompt,
                acceptance_criteria,
                recipe: recipe.clone(),
                attempt_id: attempt_id.clone(),
                attempt_token: attempt_token.clone(),
                worker_id: worker_id.to_string(),
                incarnation: incarnation.to_string(),
                lease_expires_at: "2026-11-27T04:00:00Z".to_string(),
                deadline_at: "2026-11-27T06:00:00Z".to_string(),
                unit_name: unit.clone(),
                task_kind,
                defect,
                resume_workspace_digest: parse_uuid_field(&task, "resume_workspace_digest"),
                resume_attempt_id: parse_uuid_field(&task, "resume_attempt_id"),
                plan_decision_id: parse_uuid_field(&task, "plan_decision_id"),
                feedback_id: parse_uuid_field(&task, "feedback_id"),
                feedback_sha256: parse_uuid_field(&task, "feedback_sha256"),
                repair_source_review_id: parse_uuid_field(&task, "repair_source_review_id"),
                repair_candidate_commit: parse_uuid_field(&task, "repair_candidate_commit"),
                scope_plan_decision_id: parse_uuid_field(&task, "scope_plan_decision_id"),
                parent_task_id: parse_uuid_field(&task, "parent_task_id"),
                workflow_id: parse_uuid_field(&task, "workflow_id"),
                workflow_review_id: parse_uuid_field(&task, "workflow_review_id"),
                review_target_sha256: parse_uuid_field(&task, "review_target_sha256"),
                workflow_feedback_review_id: parse_uuid_field(&task, "workflow_feedback_review_id"),
                workflow_feedback_sha256: parse_uuid_field(&task, "workflow_feedback_sha256"),
            };
            validate_lease(&lease)?;

            let recipe_digest = task["recipe_digest"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| forge_work::execution_policy::sha256_canonical(&recipe));
            if let Some(row) = db.tasks.get_mut(&task_key) {
                row["status"] = json!("running");
                row["revision"] = json!(new_rev);
                row["attempt_id"] = json!(attempt_id);
                row["latest_attempt_id"] = json!(attempt_id);
                row["pinned_recipe"] = recipe.clone();
                row["recipe_digest"] = json!(recipe_digest);
                row["updated_at"] = json!(now);
            }
            db.attempts.insert(
                attempt_id.clone(),
                json!({
                    "id": attempt_id,
                    "attempt_id": attempt_id,
                    "attempt_token": attempt_token,
                    "attempt_no": attempt_no,
                    "task_id": task_id_str,
                    "project_alias": project_alias,
                    "base_revision": base_revision,
                    "worker_id": worker_id,
                    "incarnation": incarnation,
                    "unit_name": unit,
                    "agent_profile": agent_profile,
                    "recipe": recipe,
                    "pinned_recipe": recipe,
                    "recipe_digest": recipe_digest,
                    "phase": "running",
                    "reservation_active": true,
                    "status": "running",
                    "outcome": Value::Null,
                    "summary": Value::Null,
                    "started_at": now,
                    "finished_at": Value::Null,
                    "published_at": Value::Null,
                    "lease_expired": false,
                    "deadline_exceeded": false,
                    "needs_reconcile": false,
                    "reconciled": false,
                    "result_chunks": [],
                    "result_text": "",
                }),
            );
            record_event(
                &mut db,
                &project_alias,
                task_uuid,
                "started",
                json!({
                    "attempt_id": attempt_id,
                    "attempt_no": attempt_no,
                    "worker_id": worker_id,
                    "agent_profile": agent_profile,
                    "revision": new_rev,
                }),
                &Actor::new(ActorKind::Worker, worker_id),
                None,
                None,
                false,
            );
            Ok(Some(lease))
        })();
        if result.is_err() {
            *db = snapshot;
        }
        result
    }

    fn renew(&mut self, lease: &Lease) -> Result<bool, WorkerError> {
        Ok(self.renew_status(lease, None)? == RenewStatus::Renewed)
    }

    fn renew_status(
        &mut self,
        lease: &Lease,
        _progress_signal: Option<&str>,
    ) -> Result<RenewStatus, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        let Some(task) = db.tasks.get(&lease.task_id) else {
            return Ok(RenewStatus::TaskGone);
        };
        let attempt = &db.attempts[&lease.attempt_id];
        if task["cancel_requested"].as_bool() == Some(true)
            || task["status"].as_str() == Some("cancelled")
        {
            return Ok(RenewStatus::TaskCancelled);
        }
        if attempt["deadline_exceeded"].as_bool() == Some(true) {
            return Ok(RenewStatus::DeadlineExceeded);
        }
        if attempt["lease_expired"].as_bool() == Some(true) {
            return Ok(RenewStatus::LeaseExpired);
        }
        Ok(RenewStatus::Renewed)
    }

    fn renew_deadline(
        &mut self,
        lease: &Lease,
        progress_signal: Option<&str>,
    ) -> Result<Option<RenewDeadline>, WorkerError> {
        let status = self.renew_status(lease, progress_signal)?;
        Ok(Some(RenewDeadline {
            status,
            deadline_at: (status == RenewStatus::Renewed).then(|| lease.deadline_at.clone()),
            extended: false,
        }))
    }

    fn checkpoint(&mut self, lease: &Lease, summary: &str) -> Result<(), WorkerError> {
        let mut db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        let task_uuid = Uuid::parse_str(&lease.task_id)
            .map_err(|_| WorkerError::Protocol("invalid task_id".into()))?;
        record_event(
            &mut db,
            &lease.project_alias,
            task_uuid,
            "checkpoint",
            json!({
                "attempt_id": lease.attempt_id,
                "summary": summary,
            }),
            &Actor::new(ActorKind::Worker, &lease.worker_id),
            None,
            None,
            false,
        );
        Ok(())
    }

    fn report_progress(
        &mut self,
        lease: &Lease,
        sequence: i32,
        kind: &str,
        summary: &str,
    ) -> Result<(), WorkerError> {
        let mut db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        let task_uuid = Uuid::parse_str(&lease.task_id)
            .map_err(|_| WorkerError::Protocol("invalid task_id".into()))?;
        record_event(
            &mut db,
            &lease.project_alias,
            task_uuid,
            "checkpoint",
            json!({
                "attempt_id": lease.attempt_id,
                "progress_sequence": sequence,
                "progress_kind": kind,
                "summary": summary,
            }),
            &Actor::new(ActorKind::Worker, &lease.worker_id),
            None,
            None,
            false,
        );
        Ok(())
    }

    fn append_result(
        &mut self,
        lease: &Lease,
        index: i32,
        content: &str,
    ) -> Result<(), WorkerError> {
        let mut db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        if let Some(attempt) = db.attempts.get_mut(&lease.attempt_id) {
            if let Some(chunks) = attempt["result_chunks"].as_array_mut() {
                chunks.push(json!({"index": index, "content": content}));
            }
            let mut joined = attempt["result_text"].as_str().unwrap_or("").to_string();
            joined.push_str(content);
            attempt["result_text"] = json!(joined);
        }
        Ok(())
    }

    fn publish(
        &mut self,
        lease: &Lease,
        outcome: &str,
        manifest: Option<&ResultManifest>,
        usage: Option<Value>,
        summary: &str,
        stop_proof: &StopProof,
        failure_cause: Option<&str>,
    ) -> Result<Option<PublishReceipt>, WorkerError> {
        let mut db = lock_db(&self.db);
        let snapshot = db.clone();
        let result = (|| -> Result<Option<PublishReceipt>, WorkerError> {
            Self::verify_token(&db, lease)?;
            let kind = EventKind::parse(outcome).ok_or_else(|| {
                WorkerError::Protocol(format!("unsupported publish outcome: {outcome}"))
            })?;
            let deadline_exceeded = db
                .attempts
                .get(&lease.attempt_id)
                .and_then(|a| a["deadline_exceeded"].as_bool())
                .unwrap_or(false);
            let cause = if outcome == "needs_reconcile" && deadline_exceeded {
                Some("deadline_exceeded")
            } else {
                default_cause_for_outcome(outcome, failure_cause, summary)
            };
            if kind.requires_cause() {
                let Some(cause_str) = cause else {
                    return Err(WorkerError::Protocol(format!(
                        "event {outcome} requires structured cause"
                    )));
                };
                let parsed = Cause::parse(cause_str).ok_or_else(|| {
                    WorkerError::Protocol(format!("unknown structured cause {cause_str}"))
                })?;
                if !parsed.allowed_for(kind) {
                    return Err(WorkerError::Protocol(format!(
                        "cause {cause_str} not allowed for {outcome}"
                    )));
                }
            }
            let task_uuid = Uuid::parse_str(&lease.task_id)
                .map_err(|_| WorkerError::Protocol("invalid task_id".into()))?;
            let now = db.now_iso();
            let current_rev = db
                .tasks
                .get(&lease.task_id)
                .and_then(|t| t["revision"].as_i64())
                .ok_or_else(|| WorkerError::Protocol("task missing at publish".into()))?;
            let new_rev = current_rev + 1;
            let needs_reconcile = outcome == "needs_reconcile" || !stop_proof.scope_stopped;
            let proof_json = json!({
                "unit_name": stop_proof.unit_name,
                "scope_stopped": stop_proof.scope_stopped,
                "source": stop_proof.source,
                "checked_at": stop_proof.checked_at,
            });
            let manifest_json = manifest.map(|m| {
                json!({
                    "sha256": m.sha256,
                    "byte_count": m.byte_count,
                    "chunk_count": m.chunk_count,
                })
            });

            if let Some(task) = db.tasks.get_mut(&lease.task_id) {
                task["status"] = json!(outcome);
                task["revision"] = json!(new_rev);
                task["attempt_id"] = json!(lease.attempt_id);
                task["latest_attempt_id"] = json!(lease.attempt_id);
                task["attempt_outcome"] = json!(outcome);
                task["outcome_summary"] = json!(summary);
                task["result_manifest"] = manifest_json.clone().unwrap_or(Value::Null);
                task["updated_at"] = json!(now);
                if outcome == "cancelled" {
                    task["cancelled_at"] = json!(now);
                }
            }
            if let Some(attempt) = db.attempts.get_mut(&lease.attempt_id) {
                attempt["phase"] = json!(if stop_proof.scope_stopped {
                    "stopped"
                } else {
                    "running"
                });
                attempt["reservation_active"] = json!(!stop_proof.scope_stopped);
                attempt["status"] = json!(outcome);
                attempt["outcome"] = json!(outcome);
                attempt["summary"] = json!(summary);
                attempt["outcome_summary"] = json!(summary);
                attempt["finished_at"] = json!(now);
                attempt["published_at"] = json!(now);
                attempt["stop_proof"] = proof_json.clone();
                attempt["usage"] = usage.clone().unwrap_or(Value::Null);
                attempt["result_manifest"] = manifest_json.unwrap_or(Value::Null);
                attempt["needs_reconcile"] = json!(needs_reconcile);
                attempt["reconciled"] = json!(false);
                if let Some(c) = cause {
                    attempt["cause"] = json!(c);
                }
            }
            record_event(
                &mut db,
                &lease.project_alias,
                task_uuid,
                outcome,
                json!({
                    "attempt_id": lease.attempt_id,
                    "revision": new_rev,
                    "summary": summary,
                    "stop_proof": proof_json,
                }),
                &Actor::new(ActorKind::Worker, &lease.worker_id),
                cause,
                Some(summary),
                false,
            );
            let outcome_digest =
                sha256_hex(format!("{}:{outcome}:{summary}", lease.attempt_id).as_bytes());
            Ok(Some(PublishReceipt {
                task_id: lease.task_id.clone(),
                project_alias: lease.project_alias.clone(),
                attempt_id: lease.attempt_id.clone(),
                outcome: outcome.to_string(),
                outcome_digest,
                revision: new_rev,
                status: outcome.to_string(),
                result: manifest.map(|m| PublishResult {
                    attempt_id: lease.attempt_id.clone(),
                    sha256: m.sha256.clone(),
                    byte_count: m.byte_count,
                    chunk_count: m.chunk_count,
                }),
            }))
        })();
        if result.is_err() {
            *db = snapshot;
        }
        result
    }

    fn record_stop(
        &mut self,
        lease: &Lease,
        stop_proof: &StopProof,
        summary: &str,
        cause: &str,
    ) -> Result<(), WorkerError> {
        let mut db = lock_db(&self.db);
        let snapshot = db.clone();
        let result = (|| -> Result<(), WorkerError> {
            Self::verify_token(&db, lease)?;
            let task_uuid = Uuid::parse_str(&lease.task_id)
                .map_err(|_| WorkerError::Protocol("invalid task_id".into()))?;
            let now = db.now_iso();
            let cancel_requested = db
                .tasks
                .get(&lease.task_id)
                .and_then(|t| t["cancel_requested"].as_bool())
                .unwrap_or(false);
            let current_rev = db
                .tasks
                .get(&lease.task_id)
                .and_then(|t| t["revision"].as_i64())
                .unwrap_or(1);
            let new_rev = current_rev + 1;
            let (outcome, event_cause) = if cancel_requested && stop_proof.scope_stopped {
                ("cancelled", "operator_request")
            } else {
                let normalized = match cause {
                    "deadline_exceeded" => "deadline_exceeded",
                    "lease_lost" => "lease_lost",
                    "interrupted" => "interrupted",
                    _ => "scope_stopped",
                };
                ("needs_reconcile", normalized)
            };
            let kind = EventKind::parse(outcome)
                .ok_or_else(|| WorkerError::Protocol(format!("invalid outcome {outcome}")))?;
            let parsed_cause = Cause::parse(event_cause)
                .ok_or_else(|| WorkerError::Protocol(format!("invalid cause {event_cause}")))?;
            if !parsed_cause.allowed_for(kind) {
                return Err(WorkerError::Protocol(format!(
                    "cause {event_cause} not allowed for {outcome}"
                )));
            }
            let proof_json = json!({
                "unit_name": stop_proof.unit_name,
                "scope_stopped": stop_proof.scope_stopped,
                "source": stop_proof.source,
                "checked_at": stop_proof.checked_at,
            });
            if let Some(task) = db.tasks.get_mut(&lease.task_id) {
                task["status"] = json!(outcome);
                task["revision"] = json!(new_rev);
                task["attempt_id"] = json!(lease.attempt_id);
                task["attempt_outcome"] = json!(outcome);
                task["outcome_summary"] = json!(summary);
                task["updated_at"] = json!(now);
                if outcome == "cancelled" {
                    task["cancelled_at"] = json!(now);
                }
            }
            if let Some(attempt) = db.attempts.get_mut(&lease.attempt_id) {
                attempt["status"] = json!(outcome);
                attempt["outcome"] = json!(outcome);
                attempt["summary"] = json!(summary);
                attempt["finished_at"] = json!(now);
                attempt["stop_proof"] = proof_json.clone();
                attempt["cause"] = json!(event_cause);
                attempt["needs_reconcile"] = json!(outcome == "needs_reconcile");
                attempt["reconciled"] = json!(false);
            }
            record_event(
                &mut db,
                &lease.project_alias,
                task_uuid,
                outcome,
                json!({
                    "attempt_id": lease.attempt_id,
                    "revision": new_rev,
                    "summary": summary,
                    "stop_proof": proof_json,
                }),
                &Actor::new(ActorKind::Worker, &lease.worker_id),
                Some(event_cause),
                Some(summary),
                false,
            );
            Ok(())
        })();
        if result.is_err() {
            *db = snapshot;
        }
        result
    }

    fn cancellation_requested(&mut self, lease: &Lease) -> Result<bool, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(db
            .tasks
            .get(&lease.task_id)
            .map(|t| {
                t["cancel_requested"].as_bool() == Some(true)
                    || t["status"].as_str() == Some("cancelled")
            })
            .unwrap_or(false))
    }

    fn queue_review(
        &mut self,
        lease: &Lease,
        reconciliation_receipt_id: &str,
    ) -> Result<Option<String>, WorkerError> {
        let mut db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        if let Some(task) = db.tasks.get_mut(&lease.task_id) {
            task["queued_review_receipt_id"] = json!(reconciliation_receipt_id);
        }
        Ok(None)
    }
}

impl ExecutionContextPort for SagaWorkerStore {
    fn read_plan(&mut self, lease: &Lease) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        let decision_id = lease
            .plan_decision_id
            .as_deref()
            .or(lease.scope_plan_decision_id.as_deref());
        let Some(id) = decision_id else {
            return Ok(None);
        };
        Ok(db.plan_decisions.get(id).cloned())
    }

    fn read_feedback(&mut self, lease: &Lease) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn read_workflow_feedback(&mut self, lease: &Lease) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn read_review_target(&mut self, lease: &Lease) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn read_external_review_context(
        &mut self,
        lease: &Lease,
    ) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn read_native_delivery_context(
        &mut self,
        lease: &Lease,
    ) -> Result<Option<NativeDeliveryContext>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn project_revisions(&mut self) -> Result<Vec<(String, String)>, WorkerError> {
        let db = lock_db(&self.db);
        let head = db
            .main_head
            .clone()
            .unwrap_or_else(|| "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string());
        Ok(self
            .config
            .projects
            .iter()
            .map(|(alias, _)| (alias.clone(), head.clone()))
            .collect())
    }
}

impl ReconcilerPort for SagaWorkerStore {
    fn expire_leases(&mut self) -> Result<i32, WorkerError> {
        let mut db = lock_db(&self.db);
        let expired_ids: Vec<String> = db
            .attempts
            .iter()
            .filter(|(_, a)| {
                a["status"].as_str() == Some("running")
                    && a["lease_expired"].as_bool() == Some(true)
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut count = 0;
        for attempt_id in expired_ids {
            let now = db.now_iso();
            let attempt = db.attempts[&attempt_id].clone();
            let task_id_str = attempt["task_id"].as_str().unwrap_or("").to_string();
            let project_alias = attempt["project_alias"]
                .as_str()
                .unwrap_or("homelab")
                .to_string();
            let worker_id = attempt["worker_id"]
                .as_str()
                .unwrap_or("reconciler")
                .to_string();
            let Ok(task_uuid) = Uuid::parse_str(&task_id_str) else {
                continue;
            };
            let current_rev = db
                .tasks
                .get(&task_id_str)
                .and_then(|t| t["revision"].as_i64())
                .unwrap_or(1);
            let new_rev = current_rev + 1;
            if let Some(task) = db.tasks.get_mut(&task_id_str) {
                task["status"] = json!("needs_reconcile");
                task["revision"] = json!(new_rev);
                task["attempt_outcome"] = json!("needs_reconcile");
                task["outcome_summary"] = json!("Worker lease expired before attempt finished.");
                task["updated_at"] = json!(now);
            }
            if let Some(a) = db.attempts.get_mut(&attempt_id) {
                a["status"] = json!("needs_reconcile");
                a["outcome"] = json!("needs_reconcile");
                a["summary"] = json!("Worker lease expired before attempt finished.");
                a["finished_at"] = json!(now);
                a["needs_reconcile"] = json!(true);
                a["reconciled"] = json!(false);
                a["cause"] = json!("lease_lost");
            }
            record_event(
                &mut db,
                &project_alias,
                task_uuid,
                "needs_reconcile",
                json!({
                    "attempt_id": attempt_id,
                    "revision": new_rev,
                    "summary": "Worker lease expired before attempt finished.",
                }),
                &Actor::new(ActorKind::Worker, &worker_id),
                Some("lease_lost"),
                Some("Worker lease expired before attempt finished."),
                false,
            );
            count += 1;
        }
        Ok(count)
    }

    fn pending_reconciliations(&mut self, limit: i32) -> Result<Vec<RecoveryLease>, WorkerError> {
        let db = lock_db(&self.db);
        let mut out = Vec::new();
        for a in db.attempts.values() {
            if out.len() >= limit.max(0) as usize {
                break;
            }
            if a["needs_reconcile"].as_bool() != Some(true)
                || a["reconciled"].as_bool() == Some(true)
            {
                continue;
            }
            out.push(RecoveryLease {
                owner_id: self.config.owner.clone(),
                task_id: a["task_id"].as_str().unwrap_or("").to_string(),
                project_alias: a["project_alias"].as_str().unwrap_or("homelab").to_string(),
                base_revision: a["base_revision"]
                    .as_str()
                    .unwrap_or("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                    .to_string(),
                attempt_id: a["attempt_id"].as_str().unwrap_or("").to_string(),
                worker_id: a["worker_id"].as_str().unwrap_or("").to_string(),
                incarnation: a["incarnation"].as_str().unwrap_or("").to_string(),
                unit_name: a["unit_name"].as_str().unwrap_or("").to_string(),
            });
        }
        Ok(out)
    }

    fn reconcile(
        &mut self,
        lease: &RecoveryLease,
        workspace_digest: &str,
        stop_proof: &StopProof,
    ) -> Result<String, WorkerError> {
        if !stop_proof.scope_stopped {
            return Err(WorkerError::Protocol(
                "cannot reconcile attempt without verified stop proof".to_string(),
            ));
        }
        let mut db = lock_db(&self.db);
        let task_revision = db
            .tasks
            .get(&lease.task_id)
            .and_then(|t| t["revision"].as_i64())
            .ok_or_else(|| WorkerError::Protocol(format!("missing task {}", lease.task_id)))?;
        let receipt_id = Uuid::new_v4().to_string();
        let created_at = db.now_iso();
        db.receipts.insert(
            receipt_id.clone(),
            json!({
                "id": receipt_id,
                "receipt_id": receipt_id,
                "task_id": lease.task_id,
                "attempt_id": lease.attempt_id,
                "task_revision": task_revision,
                "workspace_digest": workspace_digest,
                "stop_proof": {
                    "unit_name": stop_proof.unit_name,
                    "scope_stopped": stop_proof.scope_stopped,
                    "source": stop_proof.source,
                    "checked_at": stop_proof.checked_at,
                },
                "created_at": created_at,
            }),
        );
        if let Some(attempt) = db.attempts.get_mut(&lease.attempt_id) {
            attempt["phase"] = json!("stopped");
            attempt["reservation_active"] = json!(false);
            attempt["reconciled"] = json!(true);
            attempt["needs_reconcile"] = json!(false);
            attempt["reconciliation_receipt_id"] = json!(receipt_id);
            attempt["workspace_digest"] = json!(workspace_digest);
        }
        if let Some(task) = db.tasks.get_mut(&lease.task_id) {
            task["reconciliation_receipt_id"] = json!(receipt_id);
            task["workspace_digest"] = json!(workspace_digest);
        }
        Ok(receipt_id)
    }

    fn post_merge_available(&mut self, _owner: &str) -> Result<bool, WorkerError> {
        Ok(true)
    }
}

/// Complete handle bundle returned by `build_coding_worker`.
pub struct BuiltWorker {
    pub worker: CodingWorker,
    pub supervisor_exec: ScriptedSupervisorExec,
    pub workspaces: WorkspaceTracker,
    pub script: RunnerScript,
    pub clock: ManualClock,
    pub config: WorkerConfig,
}

/// Build a real `CodingWorker` through `CodingWorkerFactory::new` + `create()`,
/// wiring `SagaWorkerStore` over `SharedDb`, `ScriptedRunner`, `MemoryWorkspace`,
/// real `SystemdSupervisor` over `ScriptedSupervisorExec`, and real
/// `ProviderCooldown` over `ManualClock`.
pub fn build_coding_worker(
    db: SharedDb,
    root: &SafeTempDir,
    config: WorkerConfig,
    project_alias: &str,
    base_revision: &str,
    script: RunnerScript,
    clock: ManualClock,
) -> Result<BuiltWorker, String> {
    build_coding_worker_with_delivery(
        db,
        root,
        config,
        project_alias,
        base_revision,
        script,
        clock,
        None,
    )
}

/// Select the same optional event-assisted admission client as the installed host.
pub fn build_coding_worker_with_delivery(
    db: SharedDb,
    root: &SafeTempDir,
    config: WorkerConfig,
    project_alias: &str,
    base_revision: &str,
    script: RunnerScript,
    clock: ManualClock,
    delivery: Option<forge_work_worker::worker::WorkDeliveryFactory>,
) -> Result<BuiltWorker, String> {
    let cgroup_root = root.subdir(&format!("cgroup-{}", config.worker_id))?;
    let supervisor_exec = ScriptedSupervisorExec::new(cgroup_root);
    let workspaces =
        WorkspaceTracker::new(config.workspace_root.clone(), project_alias, base_revision);

    let store_db = db.clone();
    let store_factory = Box::new(move |cfg: &WorkerConfig| {
        Ok(SagaWorkerStore::new(store_db.clone(), cfg.clone()).store_handles())
    });

    let mut factory = CodingWorkerFactory::new(config.clone(), store_factory)
        .map_err(|e| format!("CodingWorkerFactory::new: {e}"))?;

    factory.delivery_factory = delivery;
    let script_clone = script.clone();
    factory.runner_factory = Some(Box::new(move |_cfg, _sup| {
        Ok(Box::new(ScriptedRunner::new(script_clone.clone())) as Box<dyn RunnerPort>)
    }));

    let ws_clone = workspaces.clone();
    factory.workspace_factory = Some(Box::new(move |_cfg| {
        Ok(Box::new(MemoryWorkspace::new(ws_clone.clone())) as Box<dyn WorkspacePort>)
    }));

    let exec_clone = supervisor_exec.clone();
    factory.supervisor_factory = Some(Box::new(move |cfg: &WorkerConfig| {
        let sup = SystemdSupervisor::new(
            cfg.clone(),
            Box::new(ProcessCommandPort::new(exec_clone.clone())),
            None,
        )
        .with_cgroup_root(exec_clone.cgroup_root());
        Ok(Box::new(sup) as Box<dyn SupervisorPort>)
    }));

    let clock_fn = clock.as_clock();
    factory.cooldown_factory = Some(Box::new(move |cfg: &WorkerConfig| {
        Ok(
            Box::new(ProviderCooldown::with_clock(cfg.clone(), clock_fn.clone()))
                as Box<dyn CooldownPort>,
        )
    }));
    factory.clock = clock.as_clock();

    let worker = factory
        .create()
        .map_err(|e| format!("CodingWorkerFactory::create: {e}"))?;

    Ok(BuiltWorker {
        worker,
        supervisor_exec,
        workspaces,
        script,
        clock,
        config,
    })
}
