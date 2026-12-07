//! The command runner provider (work_executor's
//! CommandRunnerProvider): builds one invocation per attempt -
//! prompt assembly, context staging, native auth staging, binary
//! pinning - and runs it under the supervisor with a bounded,
//! progress-aware IO pump.

use crate::worker::config::WorkerConfig;
use crate::worker::contexts::{
    ExternalReviewContext, PeerReviewContext, ReviewContext, WorkflowFeedbackContext,
};
use crate::worker::error::WorkerError;
use crate::worker::grok_policy::GROK_BINARY_SHA256;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::{GitRunner, SessionPort, SupervisorPort};
use forge_clients::process::{ProcessSessionOps, SystemProcessSession};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const CHUNK_BYTES: usize = 16_384;
pub const MUSE_BINARY_SHA256: &str =
    "d752c45dce079ee29e118804b091d81ac2b1b89b67f317b4a162fa1af1206465";

/// work_defect.TRIAGE, mirrored (forge_work::worker does not
/// depend on forge-work; the canonical copy is
/// crate::defect::TRIAGE).
pub const DEFECT_TRIAGE: &str = "Defect Plan triage: reproduce the malfunction, identify the root cause or remaining uncertainty, and recommend fix or defer with reasons. Use the normal review and decision process; a defer recommendation does not cancel or bypass implementation authority.";

/// The worker's stop signal, shared with the runner.
#[derive(Debug, Clone)]
pub struct StopFlag {
    inner: Arc<StopInner>,
}

#[derive(Debug)]
struct StopInner {
    flag: AtomicBool,
    lock: std::sync::Mutex<()>,
    cond: std::sync::Condvar,
}

impl StopFlag {
    pub fn new() -> StopFlag {
        StopFlag {
            inner: Arc::new(StopInner {
                flag: AtomicBool::new(false),
                lock: std::sync::Mutex::new(()),
                cond: std::sync::Condvar::new(),
            }),
        }
    }

    pub fn is_set(&self) -> bool {
        self.inner.flag.load(Ordering::SeqCst)
    }

    pub fn set(&self) {
        self.inner.flag.store(true, Ordering::SeqCst);
        let _guard = self.inner.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.inner.cond.notify_all();
    }

    /// Wait up to `seconds` for the flag; returns is_set()
    /// (threading.Event.wait parity).
    pub fn wait_timeout(&self, seconds: f64) -> bool {
        if self.is_set() {
            return true;
        }
        let deadline = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
        let mut guard = self.inner.lock.lock().unwrap_or_else(|p| p.into_inner());
        while !self.is_set() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, _) = self
                .inner
                .cond
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|p| p.into_inner());
            guard = next;
        }
        self.is_set()
    }
}

impl Default for StopFlag {
    fn default() -> Self {
        Self::new()
    }
}

/// The ready private logging port for CLI transport diagnostics
/// (work_cli_transport.CliDiagnosticReporter.report).
pub trait TransportDiagnosticPort {
    fn report(&mut self, lease: &Lease, diagnostic: &serde_json::Value);
}

/// The contexts a CodingWorker hands to one invocation.
#[derive(Default)]
pub struct InvocationContexts {
    pub plan: Option<serde_json::Value>,
    pub feedback: Option<ReviewContext>,
    pub peer: Option<PeerReviewContext>,
    pub peer_feedback: Option<WorkflowFeedbackContext>,
    pub external: Option<ExternalReviewContext>,
    pub verdict_retry_note: Option<String>,
}

/// Optional run-time callbacks.
#[derive(Default)]
pub struct RunCallbacks {
    /// Persists one accepted public progress report.
    pub report_progress: Option<crate::worker::progress::ProgressCallback>,
    /// Called when the agent writes output.
    pub report_activity: Option<Box<dyn FnMut()>>,
    /// Seconds left on the database deadline, if known.
    pub deadline_hint: Option<Box<dyn FnMut() -> Option<f64>>>,
}

pub(super) fn execution(outcome: &str, summary: &str) -> WorkerError {
    WorkerError::execution(outcome, summary)
}

pub(super) fn failed(summary: &str) -> WorkerError {
    execution("failed", summary)
}

pub(super) fn needs_reconcile(summary: &str) -> WorkerError {
    execution("needs_reconcile", summary)
}

pub(crate) fn error_outcome(error: &WorkerError) -> (String, String) {
    match error {
        WorkerError::Execution { outcome, summary } => (outcome.clone(), summary.clone()),
        WorkerError::Transport { .. } => (
            "failed".to_string(),
            "The coding agent returned malformed machine output.".to_string(),
        ),
        other => ("failed".to_string(), other.to_string()),
    }
}

/// Write a staged file exclusively, read-only (0o400), no-follow.
pub(super) fn write_exclusive(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let fd = nix::fcntl::open(
        path,
        nix::fcntl::OFlag::O_WRONLY
            | nix::fcntl::OFlag::O_CREAT
            | nix::fcntl::OFlag::O_EXCL
            | nix::fcntl::OFlag::O_NOFOLLOW,
        nix::sys::stat::Mode::from_bits_truncate(0o400),
    )
    .map_err(std::io::Error::from)?;
    let mut file = std::fs::File::from(fd);
    file.write_all(data)
}

pub(super) fn mkdir_700(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

/// Monotonic time and bounded waits used by the execution pump.
trait RunnerClock {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}

struct SystemRunnerClock;

impl RunnerClock for SystemRunnerClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

pub struct CommandRunnerProvider {
    config: WorkerConfig,
    supervisor: Box<dyn SupervisorPort>,
    sessions: Option<Box<dyn SessionPort>>,
    codex_sessions: Option<Box<dyn SessionPort>>,
    transport_diagnostics: Option<Box<dyn TransportDiagnosticPort>>,
    grok_transport_factory: Option<Box<dyn crate::worker::grok_acp::GrokTransportFactory>>,
    binary_hashes: BTreeMap<String, (PathBuf, [u8; 32])>,
    git: Box<dyn GitRunner>,
    process_sessions: Box<dyn ProcessSessionOps>,
    clock: Box<dyn RunnerClock>,
    provision_progress: fn(&Path) -> Result<PathBuf, crate::worker::progress::ProgressFailure>,
}

impl CommandRunnerProvider {
    pub fn new(
        config: WorkerConfig,
        supervisor: Box<dyn SupervisorPort>,
        sessions: Option<Box<dyn SessionPort>>,
        codex_sessions: Option<Box<dyn SessionPort>>,
        transport_diagnostics: Option<Box<dyn TransportDiagnosticPort>>,
        grok_transport_factory: Option<Box<dyn crate::worker::grok_acp::GrokTransportFactory>>,
        git: Box<dyn GitRunner>,
    ) -> Result<CommandRunnerProvider, WorkerError> {
        if (config.grok_transport == crate::worker::grok_acp::SELECTION)
            != grok_transport_factory.is_some()
        {
            return Err(WorkerError::Protocol(
                "Selected Grok transport requires an explicitly composed factory".to_string(),
            ));
        }
        Ok(CommandRunnerProvider {
            config,
            supervisor,
            sessions,
            codex_sessions,
            transport_diagnostics,
            grok_transport_factory,
            binary_hashes: BTreeMap::new(),
            git,
            process_sessions: Box::new(SystemProcessSession::default()),
            clock: Box::new(SystemRunnerClock),
            provision_progress: crate::worker::progress::provision,
        })
    }

    pub(super) fn report_transport_failure(&mut self, lease: &Lease, error: &WorkerError) {
        if let WorkerError::Transport { diagnostic } = error {
            if let Some(port) = &mut self.transport_diagnostics {
                if let Ok(value) = serde_json::from_str(diagnostic) {
                    port.report(lease, &value);
                }
            }
        }
    }

    /// The nonsecret recovery witness for copied native auth that
    /// could not be cleaned up (never deletion authority).
    pub(super) fn retain_native_auth_cleanup(
        &self,
        scratch: &Path,
        identity: &serde_json::Value,
    ) -> std::io::Result<()> {
        let directory = self.config.state_root.join("auth-cleanup");
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new().mode(0o700).create(&directory);
        let attempt = scratch
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let attempt_uuid = uuid::Uuid::parse_str(&attempt)
            .map(|u| u.to_string())
            .unwrap_or(attempt.clone());
        let mut witness = identity.clone();
        witness["attempt_id"] = serde_json::json!(attempt_uuid);
        witness["state"] = serde_json::json!("pending_scope_or_inode_cleanup");
        let parent = crate::worker::native_auth::open_directory(&directory)
            .map_err(std::io::Error::other)?;
        let witness_name = format!("{attempt_uuid}.json");
        let fd = nix::fcntl::openat(
            &parent,
            Path::new(&witness_name),
            nix::fcntl::OFlag::O_WRONLY
                | nix::fcntl::OFlag::O_CREAT
                | nix::fcntl::OFlag::O_EXCL
                | nix::fcntl::OFlag::O_NOFOLLOW,
            nix::sys::stat::Mode::from_bits_truncate(0o600),
        )
        .map_err(std::io::Error::from)?;
        let mut file = std::fs::File::from(fd);
        file.write_all(crate::worker::policy::canonical_json(&witness).as_bytes())?;
        file.sync_all()?;
        nix::unistd::fsync(&parent).map_err(std::io::Error::from)?;
        Ok(())
    }

    pub fn prepare(&mut self) -> Result<(), WorkerError> {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(self.config.state_root.join("attempts"))
            .map_err(|_| WorkerError::Protocol("attempt state root unavailable".to_string()))?;
        if let Some(sessions) = &mut self.sessions {
            sessions.prepare()?;
        }
        if let Some(sessions) = &mut self.codex_sessions {
            sessions.prepare()?;
        }
        for (backend, path) in &self.config.binaries {
            let actual = path.canonicalize().map_err(|_| {
                WorkerError::Protocol("Configured coding program is not executable".to_string())
            })?;
            let metadata = std::fs::metadata(&actual).map_err(|_| {
                WorkerError::Protocol("Configured coding program is not executable".to_string())
            })?;
            use std::os::unix::fs::PermissionsExt;
            if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
                return Err(WorkerError::Protocol(
                    "Configured coding program is not executable".to_string(),
                ));
            }
            let bytes = std::fs::read(&actual).map_err(|_| {
                WorkerError::Protocol("Configured coding program is not executable".to_string())
            })?;
            use sha2::Digest;
            let digest: [u8; 32] = sha2::Sha256::digest(&bytes).into();
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            if backend == "grok" && hex != GROK_BINARY_SHA256 {
                return Err(WorkerError::Protocol(
                    "Configured Grok executable does not match its pinned version".to_string(),
                ));
            }
            if backend == "muse" && hex != MUSE_BINARY_SHA256 {
                return Err(WorkerError::Protocol(
                    "Muse executable does not match its pinned adapter version".to_string(),
                ));
            }
            self.binary_hashes.insert(backend.clone(), (actual, digest));
        }
        Ok(())
    }
}

/// The factory's default transport diagnostic reporter
/// (work_cli_transport.CliDiagnosticReporter): validate the
/// structural diagnostic, then emit one canonical-JSON warning
/// line carrying the attempt identity.
pub struct LogDiagnosticReporter;

impl TransportDiagnosticPort for LogDiagnosticReporter {
    fn report(&mut self, lease: &Lease, diagnostic: &serde_json::Value) {
        if !crate::worker::cli_transport::valid_diagnostic(diagnostic) {
            return;
        }
        let mut merged = diagnostic.clone();
        merged["task_id"] = serde_json::json!(lease.task_id);
        merged["attempt_id"] = serde_json::json!(lease.attempt_id);
        eprintln!(
            "cli_transport_failure {}",
            crate::worker::policy::canonical_json(&merged)
        );
    }
}

mod execute;
mod invocation;

pub use execute::utf8_chunks;

#[cfg(test)]
mod tests;
