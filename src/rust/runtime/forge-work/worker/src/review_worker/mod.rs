//! ReviewWorker (work_review.py): one leased independent
//! verification per job, in three phases - local (snapshot,
//! prepare, fixed checks, bounded repair policy), hosted
//! (observe one admitted exact-head check set), and source
//! (one owner-authorized legacy repair import). SQL alone
//! admits repair/publication successors; passing local checks
//! never grants code review approval.
//!
//! Finish discipline: the identical finish receipt is
//! replayed exactly once on connection-class store errors;
//! checks, CLI runs, source imports, pushes and PR creation
//! are never replayed.

use crate::worker::ports_runtime::GitRunner;
use crate::worker::review_candidate::{tree_map, ReviewedCandidateProvider};
use crate::worker::review_job::{
    canonical_uuid, event_observation, gate_manifest_sha256, gate_source_digest, validate_review,
    ReviewValidationConfig, LEGACY_PROFILE,
};
use crate::worker::review_ports::{
    ChecksPort, HostedChecksPort, NativeCiPort, RepairSourcesPort, ReviewBranchPort, ReviewError,
    ReviewGitPort, ReviewStorePort, SnapshotPort,
};
use crate::worker::workspace::WorkspaceLease;
use crate::worker::WorkerError;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const SNAPSHOT_ACQUISITION_WAIT_SECONDS: u64 = 30;

/// The review worker's configuration surface (the host
/// config fields work_review reads).
#[derive(Debug, Clone)]
pub struct ReviewConfig {
    pub repositories: BTreeSet<String>,
    /// Rows for validate_review (name at index 2).
    pub required_hosted_checks_rows: Vec<Value>,
    /// The value form for gate_manifest_sha256.
    pub required_hosted_checks: Value,
    pub checks: Value,
    pub state_root: PathBuf,
    pub projects: BTreeMap<String, PathBuf>,
    pub jenkins_verification_profile: String,
    pub native_identity_protocol: String,
    pub native_delivery_mode: String,
}

impl ReviewConfig {
    pub fn new(
        repositories: BTreeSet<String>,
        required_hosted_checks_rows: Vec<Value>,
        checks: Value,
        state_root: PathBuf,
        projects: BTreeMap<String, PathBuf>,
    ) -> Self {
        let required_hosted_checks = Value::Array(required_hosted_checks_rows.clone());
        Self {
            repositories,
            required_hosted_checks_rows,
            required_hosted_checks,
            checks,
            state_root,
            projects,
            jenkins_verification_profile: LEGACY_PROFILE.to_string(),
            native_identity_protocol: "legacy-v1".to_string(),
            native_delivery_mode: "integrate-first-v1".to_string(),
        }
    }

    pub fn validation(&self) -> ReviewValidationConfig {
        ReviewValidationConfig {
            repositories: self.repositories.clone(),
            required_hosted_checks: self.required_hosted_checks_rows.clone(),
        }
    }

    pub(super) fn gate_manifest(&self, source_digest: Option<&str>) -> String {
        gate_manifest_sha256(&self.checks, &self.required_hosted_checks, source_digest)
    }
}

pub(super) fn jstr(job: &Value, key: &str) -> Result<String, ReviewError> {
    job.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| ReviewError::other(format!("review job lacks {key}")))
}

pub(super) fn jint(job: &Value, key: &str) -> i64 {
    job.get(key).and_then(Value::as_i64).unwrap_or(0)
}

pub(super) fn jbool(job: &Value, key: &str) -> bool {
    job.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub(super) fn insert(map: &mut Value, key: &str, value: Value) {
    if let Some(object) = map.as_object_mut() {
        object.insert(key.to_string(), value);
    }
}

/// The lease discipline shared by the worker thread and the
/// heartbeat thread: stop set, lost set, or a refused renew
/// loses the lease; a renew ERROR propagates as itself
/// (Python semantics - the heartbeat wrapper converts any
/// failure to lost).
pub(super) struct LeaseGuard {
    pub(super) store: Arc<dyn ReviewStorePort>,
    pub(super) job: Value,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) lost: Arc<AtomicBool>,
}

impl LeaseGuard {
    pub(super) fn require(&self) -> Result<(), ReviewError> {
        if self.stop.load(Ordering::SeqCst) || self.lost.load(Ordering::SeqCst) {
            self.lost.store(true, Ordering::SeqCst);
            return Err(ReviewError::code("review_lease_lost"));
        }
        match self.store.review_renew(&self.job) {
            Ok(true) => Ok(()),
            Ok(false) => {
                self.lost.store(true, Ordering::SeqCst);
                Err(ReviewError::code("review_lease_lost"))
            }
            Err(failure) => Err(ReviewError::other(failure.message)),
        }
    }
}

pub(super) fn spawn_heartbeat(
    guard: Arc<LeaseGuard>,
    done: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !done.load(Ordering::SeqCst) {
            if guard.require().is_err() {
                guard.lost.store(true, Ordering::SeqCst);
                return;
            }
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until && !done.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    })
}

pub(super) fn join_heartbeat(handle: std::thread::JoinHandle<()>) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !handle.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(handle);
}

/// The per-review advisory file lock (_locked): an existing
/// owner is a publication error, never a wait.
pub(super) struct ReviewLock {
    pub(super) _flock: nix::fcntl::Flock<std::os::fd::OwnedFd>,
}

pub(super) fn acquire_lock(state_root: &Path, job: &Value) -> Result<ReviewLock, ReviewError> {
    let review_id = job
        .get("review_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ReviewError::other("review job lacks review_id"))?;
    let canonical = canonical_uuid(&json!(review_id)).map_err(ReviewError::code)?;
    let path = state_root.join(format!("{canonical}.lock"));
    use nix::fcntl::{open, Flock, FlockArg, OFlag};
    use nix::sys::stat::Mode;
    let fd = open(
        &path,
        OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_NOFOLLOW,
        Mode::from_bits_truncate(0o600),
    )
    .map_err(|error| ReviewError::other(format!("review lock open failed: {error}")))?;
    match Flock::lock(fd, FlockArg::LockExclusiveNonblock) {
        Ok(flock) => Ok(ReviewLock { _flock: flock }),
        Err((_, nix::errno::Errno::EWOULDBLOCK)) => Err(ReviewError::code("review_already_owned")),
        Err((_, error)) => Err(ReviewError::other(format!(
            "review lock flock failed: {error}"
        ))),
    }
}

/// Adapts the review git port to the workspace digest's
/// GitRunner surface.
pub(super) struct ReviewGitRunner<'a>(&'a mut dyn ReviewGitPort);

impl GitRunner for ReviewGitRunner<'_> {
    fn git(&mut self, repo: &Path, args: &[&str]) -> Result<String, WorkerError> {
        let bytes = self
            .0
            .git_bytes(Some(repo), args)
            .map_err(|error| WorkerError::Protocol(error.to_string()))?;
        String::from_utf8(bytes)
            .map_err(|_| WorkerError::Protocol("git output is not UTF-8".to_string()))
    }
}

pub(super) fn workspace_lease(
    repository: &Path,
    canonical: &Path,
    task_id: &str,
    head: &str,
) -> WorkspaceLease {
    WorkspaceLease {
        path: repository.to_path_buf(),
        repository: canonical.to_path_buf(),
        git_directory: repository.join(".git"),
        task_id: task_id.to_string(),
        base_revision: head.to_string(),
        source_repository: None,
        execution_branch: None,
    }
}

pub struct ReviewWorker {
    config: ReviewConfig,
    store: Arc<dyn ReviewStorePort>,
    snapshots: Box<dyn SnapshotPort>,
    git: Box<dyn ReviewGitPort>,
    checks: Box<dyn ChecksPort>,
    candidates: ReviewedCandidateProvider,
    hosted_checks: Option<Box<dyn HostedChecksPort>>,
    native_ci: Option<Box<dyn NativeCiPort>>,
    repair_sources: Option<Box<dyn RepairSourcesPort>>,
    branch_provider: Option<Box<dyn ReviewBranchPort>>,
    stop: Arc<AtomicBool>,
}

impl ReviewWorker {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: ReviewConfig,
        store: Arc<dyn ReviewStorePort>,
        snapshots: Box<dyn SnapshotPort>,
        git: Box<dyn ReviewGitPort>,
        checks: Box<dyn ChecksPort>,
        candidates: ReviewedCandidateProvider,
        hosted_checks: Option<Box<dyn HostedChecksPort>>,
        native_ci: Option<Box<dyn NativeCiPort>>,
        repair_sources: Option<Box<dyn RepairSourcesPort>>,
        branch_provider: Option<Box<dyn ReviewBranchPort>>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            config,
            store,
            snapshots,
            git,
            checks,
            candidates,
            hosted_checks,
            native_ci,
            repair_sources,
            branch_provider,
            stop,
        }
    }

    pub fn process(&mut self, job: &Value) -> Result<(), ReviewError> {
        validate_review(&self.config.validation(), job).map_err(ReviewError::code)?;
        let phase = job.get("phase").and_then(Value::as_str);
        match phase {
            Some("hosted") => self.process_hosted(job),
            Some("source") => self.process_source(job),
            _ => self.process_local(job),
        }
        Ok(())
    }

    /// _finish: attach the event-v1 observation when the
    /// outcome lacks one, then finish; on a connection-class
    /// store error replay the identical receipt exactly once.
    pub(super) fn finish(&self, job: &Value, outcome: Value) -> Result<Value, ReviewError> {
        let mut outcome = outcome;
        if job.get("retry_policy").and_then(Value::as_str) == Some("event-v1")
            && outcome.get("retry_observation").is_none()
        {
            if let Some(observation) = event_observation(job, None, Some(&outcome), true) {
                insert(&mut outcome, "retry_observation", observation);
            }
        }
        match self.store.review_finish(job, &outcome) {
            Ok(value) => Ok(value),
            Err(failure) if failure.connection_class => self
                .store
                .review_finish(job, &outcome)
                .map_err(|failure| ReviewError::other(failure.message)),
            Err(failure) => Err(ReviewError::other(failure.message)),
        }
    }

    pub(super) fn lease_guard(
        &self,
        job: &Value,
    ) -> (Arc<LeaseGuard>, Arc<AtomicBool>, Arc<AtomicBool>) {
        let lost = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let guard = Arc::new(LeaseGuard {
            store: self.store.clone(),
            job: job.clone(),
            stop: self.stop.clone(),
            lost: lost.clone(),
        });
        (guard, done, lost)
    }

    /// _snapshot: wait out a busy workspace for at most
    /// SNAPSHOT_ACQUISITION_WAIT_SECONDS, renewing the lease
    /// at least every five seconds.
    pub(super) fn snapshot(
        &mut self,
        job: &Value,
        guard: &LeaseGuard,
    ) -> Result<crate::worker::review_ports::ReviewSnapshot, ReviewError> {
        let deadline = Instant::now() + Duration::from_secs(SNAPSHOT_ACQUISITION_WAIT_SECONDS);
        let mut next_renewal = Instant::now() - Duration::from_secs(1);
        loop {
            if self.stop.load(Ordering::SeqCst)
                || guard.lost.load(Ordering::SeqCst)
                || Instant::now() >= next_renewal
            {
                guard.require()?;
                next_renewal = Instant::now() + Duration::from_secs(5);
            }
            match self.snapshots.create(job) {
                Ok(snapshot) => {
                    guard.require()?;
                    return Ok(snapshot);
                }
                Err(ReviewError::Busy) => {
                    if Instant::now() >= deadline {
                        return Err(ReviewError::Busy);
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    let until = Instant::now() + remaining.min(Duration::from_millis(100));
                    while Instant::now() < until && !self.stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub(super) fn project_path(&self, job: &Value) -> Result<PathBuf, ReviewError> {
        let project = job
            .get("project_alias")
            .and_then(Value::as_str)
            .ok_or_else(|| ReviewError::other("review job lacks project_alias"))?;
        self.config
            .projects
            .get(project)
            .cloned()
            .ok_or_else(|| ReviewError::other("review project is not configured"))
    }

    pub(super) fn gate_digest(&mut self, repo: &Path, head: &str) -> Result<String, ReviewError> {
        let tree = tree_map(&mut *self.git, repo, head)?;
        Ok(gate_source_digest(
            &tree,
            &self.config.jenkins_verification_profile,
        ))
    }
}

/// The local phase's accumulated state, read by the generic
/// failure handler exactly as Python's enclosing scope does.
pub(super) struct LocalState {
    pub(super) head: Option<String>,
    pub(super) candidate_digest: String,
    pub(super) source_gate_digest: Option<String>,
    pub(super) gate_changes: bool,
    pub(super) requires_new: bool,
    pub(super) integration_base: String,
    pub(super) stage: &'static str,
}

pub(super) fn str_field(value: &Value, key: &str) -> Result<String, ReviewError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| ReviewError::other(format!("document lacks {key}")))
}

mod local;
mod remote;

#[cfg(test)]
#[path = "remote_test.rs"]
mod remote_tests;
