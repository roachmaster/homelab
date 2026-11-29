//! Pure request, policy, response, and error contracts for `forge-clients::process`.

use super::boot::Config;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

/// Prepared bounded subprocess request.
///
/// Every policy dimension — environment, stdin, stdio capture bounds, timeout,
/// teardown, and optional Unix credentials — is expressed explicitly as data
/// and validated before any OS spawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessRequest {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: EnvPolicy,
    pub stdin: StdinPolicy,
    pub stdio: StdioPolicy,
    pub timeout: TimeoutPolicy,
    pub teardown: TeardownPolicy,
    pub credentials: Option<UnixCredentials>,
}

/// Explicit environment policy for a subprocess invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvPolicy {
    /// Inherit the parent process environment unchanged.
    Inherit,
    /// Inherit the parent process environment with explicit overrides.
    InheritWith(BTreeMap<String, String>),
    /// Clear the environment, retain only allowlisted host keys, and set explicit overrides.
    Cleared {
        retain: Vec<String>,
        set: BTreeMap<String, String>,
    },
}

/// Explicit standard-input policy for a subprocess invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StdinPolicy {
    /// Redirect standard input from `/dev/null`.
    Null,
    /// Pipe the provided bytes to standard input and close it.
    Bytes(Vec<u8>),
    /// Inherit the parent process standard input.
    Inherit,
}

/// Explicit standard-output / standard-error policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StdioPolicy {
    /// Capture stdout (and optionally stderr) with optional per-stream byte caps.
    Capture {
        max_stdout: Option<usize>,
        max_stderr: Option<usize>,
        discard_stderr: bool,
    },
    /// Inherit the parent process stdout and stderr.
    Inherit,
    /// Discard both stdout and stderr to `/dev/null`.
    Null,
}

/// Explicit wall-clock timeout policy.
///
/// `Unbounded` is an explicit, reviewable choice that `boot::Config` can forbid
/// in daemon hosts (`allow_unbounded: false`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeoutPolicy {
    Bounded(Duration),
    Unbounded,
}

/// Explicit teardown policy applied when a bounded subprocess exceeds its timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeardownPolicy {
    /// Terminate and reap the direct child process only.
    KillChild,
    /// Spawn the child in its own Unix process group (`process_group(0)`), send
    /// `SIGTERM` to the group, wait up to `grace`, then `SIGKILL` the group and
    /// wait up to `kill_wait` to confirm group cleanup.
    ProcessGroup {
        grace: Duration,
        kill_wait: Duration,
    },
}

/// Unix process credentials (`uid` and `gid`).
///
/// Supplementary groups are NOT cleared by `forge-clients::process`:
/// `std::os::unix::process::CommandExt::groups` is unstable on stable Rust and
/// `pre_exec` is disallowed under workspace `unsafe_code = "forbid"`. Callers
/// must explicitly acknowledge this limitation by setting
/// `clear_supplementary_groups: false`; requests with `true` are rejected at
/// validation time. `forge-ci-verifier`'s `child.rs` remains the sole
/// `setgroups(&[])` sandbox binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnixCredentials {
    pub uid: u32,
    pub gid: u32,
    pub clear_supplementary_groups: bool,
}

impl UnixCredentials {
    /// Construct credentials setting only `uid` and `gid`, explicitly
    /// acknowledging that supplementary groups are not cleared.
    pub const fn uid_gid_only(uid: u32, gid: u32) -> Self {
        Self {
            uid,
            gid,
            clear_supplementary_groups: false,
        }
    }
}

/// Normalized exit status of a completed subprocess.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitStatus {
    Exited(i32),
    Signaled(i32),
}

impl ExitStatus {
    /// Returns `true` when the subprocess exited cleanly with status code `0`.
    pub const fn success(self) -> bool {
        matches!(self, Self::Exited(0))
    }

    /// Returns the numeric exit code, or `None` if terminated by a signal.
    pub const fn code(self) -> Option<i32> {
        match self {
            Self::Exited(c) => Some(c),
            Self::Signaled(_) => None,
        }
    }

    /// Returns the terminating signal number, or `None` if exited normally.
    pub const fn signal(self) -> Option<i32> {
        match self {
            Self::Exited(_) => None,
            Self::Signaled(s) => Some(s),
        }
    }

    /// Returns the exit code, or `-signal` if terminated by a signal.
    pub const fn code_or_neg_signal(self) -> i32 {
        match self {
            Self::Exited(c) => c,
            Self::Signaled(s) => -s,
        }
    }
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exited(code) => write!(f, "exit status: {code}"),
            Self::Signaled(sig) => write!(f, "signal: {sig}"),
        }
    }
}

/// Captured outcome of one bounded subprocess execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessResponse {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub cleanup_confirmed: bool,
}

impl ProcessResponse {
    /// Convenience constructor for a completed, non-timed-out, non-truncated response.
    pub fn completed(status: ExitStatus, stdout: Vec<u8>, stderr: Vec<u8>) -> Self {
        Self {
            status,
            stdout,
            stderr,
            timed_out: false,
            stdout_truncated: false,
            stderr_truncated: false,
            cleanup_confirmed: true,
        }
    }
}

/// Typed failure from validating, spawning, bounding, or cleaning up a subprocess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessError {
    InvalidRequest(String),
    SpawnFailed {
        program: String,
        message: String,
    },
    TimedOut {
        elapsed: Duration,
        cleanup_confirmed: bool,
    },
    CleanupUnconfirmed(String),
    Io(String),
}

impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(msg) => write!(f, "invalid process request: {msg}"),
            Self::SpawnFailed { program, message } => {
                write!(f, "failed to spawn {program}: {message}")
            }
            Self::TimedOut {
                elapsed,
                cleanup_confirmed,
            } => write!(
                f,
                "process timed out after {:.3}s (cleanup_confirmed={cleanup_confirmed})",
                elapsed.as_secs_f64()
            ),
            Self::CleanupUnconfirmed(msg) => write!(f, "process cleanup unconfirmed: {msg}"),
            Self::Io(msg) => write!(f, "process I/O error: {msg}"),
        }
    }
}

impl Error for ProcessError {}

fn validate_env_key(key: &str, context: &str) -> Result<(), ProcessError> {
    if key.is_empty() {
        return Err(ProcessError::InvalidRequest(format!(
            "{context} contains an empty environment key"
        )));
    }
    if key.contains('\0') || key.contains('=') {
        return Err(ProcessError::InvalidRequest(format!(
            "{context} contains invalid character in environment key {key:?}"
        )));
    }
    Ok(())
}

fn validate_env_value(key: &str, value: &str, context: &str) -> Result<(), ProcessError> {
    if value.contains('\0') {
        return Err(ProcessError::InvalidRequest(format!(
            "{context} contains NUL byte in value for environment key {key:?}"
        )));
    }
    Ok(())
}

impl ProcessRequest {
    /// Validate this request purely against `config` before any OS spawn or
    /// memory-double response dequeue.
    pub fn validate(&self, config: &Config) -> Result<(), ProcessError> {
        config
            .validate()
            .map_err(|err| ProcessError::InvalidRequest(err.to_string()))?;

        let Some(program) = self.argv.first() else {
            return Err(ProcessError::InvalidRequest(
                "argv must not be empty".into(),
            ));
        };
        if program.trim().is_empty() {
            return Err(ProcessError::InvalidRequest(
                "argv[0] must not be empty or whitespace".into(),
            ));
        }
        if self.argv.iter().any(|arg| arg.contains('\0')) {
            return Err(ProcessError::InvalidRequest(
                "argv elements must not contain NUL bytes".into(),
            ));
        }
        if let Some(cwd) = &self.cwd {
            if cwd.as_os_str().is_empty() {
                return Err(ProcessError::InvalidRequest(
                    "cwd must not be empty when specified".into(),
                ));
            }
        }

        match &self.env {
            EnvPolicy::Inherit => {}
            EnvPolicy::InheritWith(map) => {
                for (key, value) in map {
                    validate_env_key(key, "EnvPolicy::InheritWith")?;
                    validate_env_value(key, value, "EnvPolicy::InheritWith")?;
                }
            }
            EnvPolicy::Cleared { retain, set } => {
                for key in retain {
                    validate_env_key(key, "EnvPolicy::Cleared.retain")?;
                }
                for (key, value) in set {
                    validate_env_key(key, "EnvPolicy::Cleared.set")?;
                    validate_env_value(key, value, "EnvPolicy::Cleared.set")?;
                }
            }
        }

        match self.timeout {
            TimeoutPolicy::Bounded(limit) => {
                if limit.is_zero() {
                    return Err(ProcessError::InvalidRequest(
                        "TimeoutPolicy::Bounded duration must be greater than zero".into(),
                    ));
                }
                if let Some(max_timeout) = config.max_timeout {
                    if limit > max_timeout {
                        return Err(ProcessError::InvalidRequest(format!(
                            "TimeoutPolicy::Bounded ({limit:?}) exceeds configured max_timeout ({max_timeout:?})"
                        )));
                    }
                }
            }
            TimeoutPolicy::Unbounded => {
                if !config.allow_unbounded {
                    return Err(ProcessError::InvalidRequest(
                        "TimeoutPolicy::Unbounded is disallowed by Config.allow_unbounded=false"
                            .into(),
                    ));
                }
            }
        }

        if let StdioPolicy::Capture {
            max_stdout,
            max_stderr,
            ..
        } = &self.stdio
        {
            if *max_stdout == Some(0) {
                return Err(ProcessError::InvalidRequest(
                    "StdioPolicy::Capture max_stdout must not be Some(0)".into(),
                ));
            }
            if *max_stderr == Some(0) {
                return Err(ProcessError::InvalidRequest(
                    "StdioPolicy::Capture max_stderr must not be Some(0)".into(),
                ));
            }
            if let Some(cap) = config.max_capture_bytes {
                if max_stdout.is_some_and(|n| n > cap) {
                    return Err(ProcessError::InvalidRequest(format!(
                        "max_stdout exceeds configured max_capture_bytes ({cap})"
                    )));
                }
                if max_stderr.is_some_and(|n| n > cap) {
                    return Err(ProcessError::InvalidRequest(format!(
                        "max_stderr exceeds configured max_capture_bytes ({cap})"
                    )));
                }
            }
        }

        if let TeardownPolicy::ProcessGroup { grace, kill_wait } = self.teardown {
            if grace.is_zero() && kill_wait.is_zero() {
                return Err(ProcessError::InvalidRequest(
                    "TeardownPolicy::ProcessGroup requires non-zero grace or kill_wait".into(),
                ));
            }
            if matches!(self.stdin, StdinPolicy::Inherit) {
                return Err(ProcessError::InvalidRequest(
                    "StdinPolicy::Inherit cannot be paired with TeardownPolicy::ProcessGroup"
                        .into(),
                ));
            }
        }

        if let Some(creds) = self.credentials {
            if creds.clear_supplementary_groups {
                return Err(ProcessError::InvalidRequest(
                    "UnixCredentials.clear_supplementary_groups must be false (forge-clients::process does not clear supplementary groups; use forge-ci-verifier child.rs for setgroups isolation)".into(),
                ));
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_request() -> ProcessRequest {
        ProcessRequest {
            argv: vec!["/bin/true".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: None,
                max_stderr: None,
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(5)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        }
    }

    #[test]
    fn rejects_empty_or_whitespace_argv() {
        let cfg = Config::default();
        let mut req = valid_request();
        req.argv.clear();
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));

        req.argv = vec!["   ".into()];
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));

        req.argv = vec!["/bin/echo".into(), "bad\0arg".into()];
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));
    }

    #[test]
    fn enforces_timeout_policies_and_config_bounds() {
        let mut req = valid_request();
        req.timeout = TimeoutPolicy::Bounded(Duration::ZERO);
        assert!(matches!(
            req.validate(&Config::default()),
            Err(ProcessError::InvalidRequest(_))
        ));

        req.timeout = TimeoutPolicy::Unbounded;
        assert!(matches!(
            req.validate(&Config::default()),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(req.validate(&Config::allow_unbounded()).is_ok());

        req.timeout = TimeoutPolicy::Bounded(Duration::from_secs(30));
        let capped = Config {
            allow_unbounded: false,
            max_capture_bytes: None,
            max_timeout: Some(Duration::from_secs(10)),
        };
        assert!(matches!(
            req.validate(&capped),
            Err(ProcessError::InvalidRequest(_))
        ));
    }

    #[test]
    fn rejects_zero_capture_caps_and_conflicting_group_policies() {
        let cfg = Config::default();

        let mut req = valid_request();
        req.stdio = StdioPolicy::Capture {
            max_stdout: Some(0),
            max_stderr: None,
            discard_stderr: false,
        };
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));

        let mut req = valid_request();
        req.stdio = StdioPolicy::Capture {
            max_stdout: None,
            max_stderr: Some(0),
            discard_stderr: false,
        };
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));

        let mut req = valid_request();
        req.teardown = TeardownPolicy::ProcessGroup {
            grace: Duration::ZERO,
            kill_wait: Duration::ZERO,
        };
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));

        let mut req = valid_request();
        req.stdin = StdinPolicy::Inherit;
        req.teardown = TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
        };
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));
    }

    #[test]
    fn rejects_invalid_env_entries_and_unacknowledged_supplementary_groups() {
        let cfg = Config::default();

        let mut req = valid_request();
        req.env = EnvPolicy::Cleared {
            retain: vec!["".into()],
            set: BTreeMap::new(),
        };
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));

        let mut set = BTreeMap::new();
        set.insert("KEY".into(), "val\0ue".into());
        req.env = EnvPolicy::Cleared {
            retain: vec!["PATH".into()],
            set,
        };
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));

        let mut req = valid_request();
        req.credentials = Some(UnixCredentials {
            uid: 1000,
            gid: 1000,
            clear_supplementary_groups: true,
        });
        assert!(matches!(
            req.validate(&cfg),
            Err(ProcessError::InvalidRequest(_))
        ));

        req.credentials = Some(UnixCredentials::uid_gid_only(1000, 1000));
        assert!(req.validate(&cfg).is_ok());
    }
}
