//! Hardened `GitClient<P>` decorator over `forge-clients::process`.
//!
//! Pins studio-grade git environment hygiene, capture bounds, bounded timeout,
//! and process-group teardown as pure data so every git-calling crate shares
//! one audited policy with Mac/Linux parity by construction.

use crate::process::{
    EnvPolicy, ExitStatus, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Binding identifier published when the `git` client is enabled in `FacadeConfig`.
pub const GIT_BINDING: &str = "forge.clients.git";
pub const DEFAULT_GIT_PROGRAM: &str = "/usr/bin/git";
pub const DEFAULT_GIT_PATH: &str = "/usr/bin";
pub const DEFAULT_GIT_MAX_STDOUT: usize = 16 * 1024 * 1024;
/// The protected verifier admits at most 128 MiB of complete bundle input.
pub const MAX_WORKSPACE_BUNDLE_BYTES: usize = 128 * 1024 * 1024;
pub const DEFAULT_GIT_MAX_STDERR: usize = 1024 * 1024;
pub const DEFAULT_GIT_TIMEOUT_SECS: u64 = 40;
pub const DEFAULT_GIT_GRACE_SECS: u64 = 2;
pub const DEFAULT_GIT_KILL_WAIT_SECS: u64 = 2;

/// Studio-grade git execution policy expressed purely as data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitPolicy {
    pub program: String,
    pub max_stdout: Option<usize>,
    pub max_stderr: Option<usize>,
    pub discard_stderr: bool,
    pub timeout: Duration,
    pub teardown: TeardownPolicy,
    pub no_optional_locks: bool,
    /// Use the fixed, read-only repository credential projection in a workspace Job.
    pub workspace_reader: bool,
    /// Trust exactly this directory as a git safe.directory, for a consumer
    /// whose uid differs from the checkout's owner (the muse writer runs as
    /// root over a uid-1000 checkout since PR #77). Emitted as environment
    /// configuration in `env_policy`, the one config channel that survives
    /// the pinned GIT_CONFIG_NOSYSTEM / GIT_CONFIG_GLOBAL=/dev/null hygiene.
    pub trusted_directory: Option<PathBuf>,
}

impl Default for GitPolicy {
    fn default() -> Self {
        Self {
            program: DEFAULT_GIT_PROGRAM.to_string(),
            max_stdout: Some(DEFAULT_GIT_MAX_STDOUT),
            max_stderr: Some(DEFAULT_GIT_MAX_STDERR),
            discard_stderr: false,
            timeout: Duration::from_secs(DEFAULT_GIT_TIMEOUT_SECS),
            teardown: TeardownPolicy::ProcessGroup {
                grace: Duration::from_secs(DEFAULT_GIT_GRACE_SECS),
                kill_wait: Duration::from_secs(DEFAULT_GIT_KILL_WAIT_SECS),
            },
            no_optional_locks: false,
            workspace_reader: false,
            trusted_directory: None,
        }
    }
}

impl GitPolicy {
    /// Enable or disable `--no-optional-locks` on every git invocation.
    pub fn with_no_optional_locks(mut self, enabled: bool) -> Self {
        self.no_optional_locks = enabled;
        self
    }

    /// Trust exactly this directory as a git safe.directory on every
    /// invocation (see the `trusted_directory` field). Narrowly scoped: the
    /// one named directory, only for processes this policy spawns.
    pub fn with_trusted_directory(mut self, directory: PathBuf) -> Self {
        self.trusted_directory = Some(directory);
        self
    }

    /// Override the default bounded timeout for requests built with this policy.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Override the stdout capture byte cap.
    pub fn with_max_stdout(mut self, max_stdout: Option<usize>) -> Self {
        self.max_stdout = max_stdout;
        self
    }

    /// Return the pinned cleared environment policy (`PATH=/usr/bin`, `LANG=C`,
    /// `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_TERMINAL_PROMPT=0`).
    pub fn env_policy(&self) -> EnvPolicy {
        let mut set = BTreeMap::from([
            ("PATH".to_string(), DEFAULT_GIT_PATH.to_string()),
            ("LANG".to_string(), "C".to_string()),
            ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
            ("GIT_CONFIG_GLOBAL".to_string(), "/dev/null".to_string()),
            ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ]);
        if self.workspace_reader {
            set.insert("HOME".into(), "/home/forge".into());
        }
        if let Some(dir) = &self.trusted_directory {
            set.insert("GIT_CONFIG_COUNT".into(), "1".into());
            set.insert("GIT_CONFIG_KEY_0".into(), "safe.directory".into());
            set.insert(
                "GIT_CONFIG_VALUE_0".into(),
                dir.to_string_lossy().into_owned(),
            );
        }
        EnvPolicy::Cleared {
            retain: Vec::new(),
            set,
        }
    }
}

/// Typed failure produced by `GitClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitError {
    Process(ProcessError),
    NonZero {
        args: Vec<String>,
        status: ExitStatus,
        stderr: String,
    },
    Truncated {
        stream: &'static str,
    },
    CleanupUnconfirmed,
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Process(err) => write!(f, "git process error: {err}"),
            Self::NonZero {
                args,
                status,
                stderr,
            } => write!(
                f,
                "git {} exited with {status}: {}",
                args.join(" "),
                stderr.trim()
            ),
            Self::Truncated { stream } => write!(f, "git {stream} exceeded capture limit"),
            Self::CleanupUnconfirmed => write!(f, "git process group cleanup unconfirmed"),
        }
    }
}

impl Error for GitError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Process(err) => Some(err),
            Self::NonZero { .. } | Self::Truncated { .. } | Self::CleanupUnconfirmed => None,
        }
    }
}

/// Hardened git client decorating any bounded `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct GitClient<P = SystemProcessClient> {
    client: P,
    policy: GitPolicy,
}

impl Default for GitClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), GitPolicy::default())
    }
}

impl<P> GitClient<P> {
    pub fn new(client: P, policy: GitPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, GitPolicy::default())
    }

    pub fn policy(&self) -> &GitPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    /// Construct the exact `ProcessRequest` for one git invocation against `repo`.
    pub fn build_request(
        &self,
        repo: &Path,
        args: &[&str],
        timeout_override: Option<Duration>,
    ) -> ProcessRequest {
        let mut argv = Vec::with_capacity(args.len() + 4);
        argv.push(self.policy.program.clone());
        if self.policy.no_optional_locks {
            argv.push("--no-optional-locks".to_string());
        }
        argv.push("-C".to_string());
        argv.push(repo.to_string_lossy().into_owned());
        argv.extend(args.iter().map(|arg| (*arg).to_string()));

        ProcessRequest {
            argv,
            cwd: None,
            env: self.policy.env_policy(),
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: self.policy.max_stdout,
                max_stderr: self.policy.max_stderr,
                discard_stderr: self.policy.discard_stderr,
            },
            timeout: TimeoutPolicy::Bounded(timeout_override.unwrap_or(self.policy.timeout)),
            teardown: self.policy.teardown,
            credentials: None,
        }
    }
}

impl<P> GitClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    /// Execute a git command with the policy's configured bounded timeout.
    pub fn run_bytes(&self, repo: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
        self.execute_request(repo, args, None)
    }

    /// Execute a git command with an explicit per-call bounded timeout override.
    pub fn run_bytes_with_timeout(
        &self,
        repo: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> Result<Vec<u8>, GitError> {
        self.execute_request(repo, args, Some(timeout))
    }

    fn execute_request(
        &self,
        repo: &Path,
        args: &[&str],
        timeout_override: Option<Duration>,
    ) -> Result<Vec<u8>, GitError> {
        self.checked_output(self.build_request(repo, args, timeout_override), args)
    }

    pub(super) fn workspace_bundle(&self, repo: &Path, branch: &str) -> Result<Vec<u8>, GitError> {
        let reference = super::ops::feature_ref(branch)?;
        let args = super::ops::bundle_args(&reference);
        let mut request = self.build_request(repo, &args, None);
        if let StdioPolicy::Capture { max_stdout, .. } = &mut request.stdio {
            *max_stdout = Some(MAX_WORKSPACE_BUNDLE_BYTES);
        }
        self.checked_output(request, &args)
    }

    fn checked_output(&self, request: ProcessRequest, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let response = self.client.execute(request).map_err(|err| match err {
            ProcessError::CleanupUnconfirmed(_)
            | ProcessError::TimedOut {
                cleanup_confirmed: false,
                ..
            } => GitError::CleanupUnconfirmed,
            other => GitError::Process(other),
        })?;

        if !response.cleanup_confirmed {
            return Err(GitError::CleanupUnconfirmed);
        }
        if response.stdout_truncated {
            return Err(GitError::Truncated { stream: "stdout" });
        }
        if response.stderr_truncated {
            return Err(GitError::Truncated { stream: "stderr" });
        }
        if !response.status.success() {
            return Err(GitError::NonZero {
                args: args.iter().map(|a| (*a).to_string()).collect(),
                status: response.status,
                stderr: String::from_utf8_lossy(&response.stderr).into_owned(),
            });
        }
        Ok(response.stdout)
    }
}
