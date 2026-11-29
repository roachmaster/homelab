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
use std::path::Path;
use std::time::Duration;

pub const DEFAULT_GIT_PROGRAM: &str = "/usr/bin/git";
pub const DEFAULT_GIT_PATH: &str = "/usr/bin";
pub const DEFAULT_GIT_MAX_STDOUT: usize = 16 * 1024 * 1024;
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
        }
    }
}

impl GitPolicy {
    /// Enable or disable `--no-optional-locks` on every git invocation.
    pub fn with_no_optional_locks(mut self, enabled: bool) -> Self {
        self.no_optional_locks = enabled;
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
        EnvPolicy::Cleared {
            retain: Vec::new(),
            set: BTreeMap::from([
                ("PATH".to_string(), DEFAULT_GIT_PATH.to_string()),
                ("LANG".to_string(), "C".to_string()),
                ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
                ("GIT_CONFIG_GLOBAL".to_string(), "/dev/null".to_string()),
                ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
            ]),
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
        let request = self.build_request(repo, args, timeout_override);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;

    #[test]
    fn build_request_pins_studio_git_hygiene_and_bounds() {
        let double = MemoryProcessClient::new();
        let git = GitClient::new(double, GitPolicy::default().with_no_optional_locks(true));
        let req = git.build_request(Path::new("/repo"), &["rev-parse", "HEAD"], None);

        assert_eq!(
            req.argv,
            vec![
                "/usr/bin/git",
                "--no-optional-locks",
                "-C",
                "/repo",
                "rev-parse",
                "HEAD",
            ]
        );
        assert_eq!(req.cwd, None);
        assert_eq!(req.stdin, StdinPolicy::Null);
        assert_eq!(
            req.stdio,
            StdioPolicy::Capture {
                max_stdout: Some(16 * 1024 * 1024),
                max_stderr: Some(1024 * 1024),
                discard_stderr: false,
            }
        );
        assert_eq!(req.timeout, TimeoutPolicy::Bounded(Duration::from_secs(40)));
        assert_eq!(
            req.teardown,
            TeardownPolicy::ProcessGroup {
                grace: Duration::from_secs(2),
                kill_wait: Duration::from_secs(2),
            }
        );
        assert_eq!(req.credentials, None);
        match req.env {
            EnvPolicy::Cleared { retain, set } => {
                assert!(retain.is_empty());
                assert_eq!(set.get("PATH").map(String::as_str), Some("/usr/bin"));
                assert_eq!(set.get("LANG").map(String::as_str), Some("C"));
                assert_eq!(
                    set.get("GIT_CONFIG_NOSYSTEM").map(String::as_str),
                    Some("1")
                );
                assert_eq!(
                    set.get("GIT_CONFIG_GLOBAL").map(String::as_str),
                    Some("/dev/null")
                );
                assert_eq!(
                    set.get("GIT_TERMINAL_PROMPT").map(String::as_str),
                    Some("0")
                );
            }
            other => panic!("expected cleared env, got {other:?}"),
        }
    }

    #[test]
    fn maps_success_nonzero_truncation_timeout_and_unconfirmed_cleanup() {
        let double = MemoryProcessClient::new();
        double.push_exit(0, b"deadbeef\n", b"");
        double.push_exit(128, b"", b"fatal: not a git repository\n");
        double.push_truncated(
            ExitStatus::Exited(0),
            b"cut".to_vec(),
            Vec::new(),
            true,
            false,
        );
        double.push_truncated(
            ExitStatus::Exited(0),
            Vec::new(),
            b"cut".to_vec(),
            false,
            true,
        );
        double.push_timeout(Duration::from_secs(5), true);
        double.push_timeout(Duration::from_secs(5), false);
        double.push_response(ProcessResponse {
            status: ExitStatus::Exited(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
            timed_out: false,
            stdout_truncated: false,
            stderr_truncated: false,
            cleanup_confirmed: false,
        });

        let git = GitClient::with_default_policy(double.clone());
        let repo = Path::new("/repo");

        assert_eq!(
            git.run_bytes(repo, &["rev-parse", "HEAD"]).unwrap(),
            b"deadbeef\n"
        );

        let nz = git.run_bytes(repo, &["status"]).unwrap_err();
        assert!(matches!(
            nz,
            GitError::NonZero {
                status: ExitStatus::Exited(128),
                ..
            }
        ));

        assert_eq!(
            git.run_bytes(repo, &["archive", "HEAD"]).unwrap_err(),
            GitError::Truncated { stream: "stdout" }
        );
        assert_eq!(
            git.run_bytes(repo, &["log"]).unwrap_err(),
            GitError::Truncated { stream: "stderr" }
        );

        let timed_ok = git
            .run_bytes_with_timeout(repo, &["fsck"], Duration::from_secs(5))
            .unwrap_err();
        assert!(matches!(
            timed_ok,
            GitError::Process(ProcessError::TimedOut {
                cleanup_confirmed: true,
                ..
            })
        ));

        assert_eq!(
            git.run_bytes_with_timeout(repo, &["fsck"], Duration::from_secs(5))
                .unwrap_err(),
            GitError::CleanupUnconfirmed
        );
        assert_eq!(
            git.run_bytes(repo, &["status"]).unwrap_err(),
            GitError::CleanupUnconfirmed
        );

        // Zero timeout is rejected purely before popping any response.
        assert!(matches!(
            git.run_bytes_with_timeout(repo, &["status"], Duration::ZERO),
            Err(GitError::Process(ProcessError::InvalidRequest(_)))
        ));
        assert_eq!(double.recorded_requests().len(), 7);
    }
}
