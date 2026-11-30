//! Bounded text output and shared pure request/policy validation helpers for tool families.

use crate::process::{
    self, EnvPolicy, ExitStatus, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy,
    StdioPolicy, TeardownPolicy, TimeoutPolicy,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Default per-call stdout capture bound (16 MiB) for tool command families.
pub const DEFAULT_TOOL_MAX_STDOUT: usize = 16 * 1024 * 1024;
/// Default per-call stderr capture bound (1 MiB) for tool command families.
pub const DEFAULT_TOOL_MAX_STDERR: usize = 1024 * 1024;
/// Default SIGTERM grace window (seconds) for process-group teardown.
pub const DEFAULT_TOOL_GRACE_SECS: u64 = 2;
/// Default SIGKILL wait window (seconds) for process-group teardown.
pub const DEFAULT_TOOL_KILL_WAIT_SECS: u64 = 2;

/// Default Unix process-group teardown policy applied to tool command families.
pub fn default_tool_teardown() -> TeardownPolicy {
    TeardownPolicy::ProcessGroup {
        grace: Duration::from_secs(DEFAULT_TOOL_GRACE_SECS),
        kill_wait: Duration::from_secs(DEFAULT_TOOL_KILL_WAIT_SECS),
    }
}

/// Structured bounded text output decoded lossily from a [`ProcessResponse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundedText {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub cleanup_confirmed: bool,
}

impl From<ProcessResponse> for BoundedText {
    fn from(response: ProcessResponse) -> Self {
        Self {
            status: response.status,
            stdout: String::from_utf8_lossy(&response.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&response.stderr).into_owned(),
            timed_out: response.timed_out,
            stdout_truncated: response.stdout_truncated,
            stderr_truncated: response.stderr_truncated,
            cleanup_confirmed: response.cleanup_confirmed,
        }
    }
}

#[allow(dead_code, clippy::too_many_arguments)]
pub(crate) fn build_bounded_request_with_stdin(
    argv: Vec<String>,
    cwd: Option<PathBuf>,
    env: EnvPolicy,
    stdin: StdinPolicy,
    max_stdout: usize,
    max_stderr: usize,
    discard_stderr: bool,
    timeout: TimeoutPolicy,
    teardown: TeardownPolicy,
) -> ProcessRequest {
    ProcessRequest {
        argv,
        cwd,
        env,
        stdin,
        stdio: StdioPolicy::Capture {
            max_stdout: Some(max_stdout),
            max_stderr: Some(max_stderr),
            discard_stderr,
        },
        timeout,
        teardown,
        credentials: None,
    }
}

#[allow(dead_code, clippy::too_many_arguments)]
pub(crate) fn build_bounded_request(
    argv: Vec<String>,
    cwd: Option<PathBuf>,
    env: EnvPolicy,
    max_stdout: usize,
    max_stderr: usize,
    discard_stderr: bool,
    timeout: TimeoutPolicy,
    teardown: TeardownPolicy,
) -> ProcessRequest {
    build_bounded_request_with_stdin(
        argv,
        cwd,
        env,
        StdinPolicy::Null,
        max_stdout,
        max_stderr,
        discard_stderr,
        timeout,
        teardown,
    )
}

#[allow(dead_code)]
pub(crate) fn validate_program(field: &str, program: &str) -> Result<(), String> {
    if program.trim().is_empty() {
        return Err(format!("{field} must not be empty or whitespace"));
    }
    if program.contains('\0') {
        return Err(format!("{field} must not contain NUL bytes"));
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn validate_tool_bounds(
    family: &str,
    proc_cfg: &process::Config,
    max_stdout: usize,
    max_stderr: usize,
    teardown: TeardownPolicy,
) -> Result<(), String> {
    if max_stdout == 0 {
        return Err(format!("{family}.policy.max_stdout must be greater than 0"));
    }
    if max_stderr == 0 {
        return Err(format!("{family}.policy.max_stderr must be greater than 0"));
    }
    if let Some(cap) = proc_cfg.max_capture_bytes {
        if max_stdout > cap {
            return Err(format!(
                "{family}.policy.max_stdout exceeds process max_capture_bytes ({cap})"
            ));
        }
        if max_stderr > cap {
            return Err(format!(
                "{family}.policy.max_stderr exceeds process max_capture_bytes ({cap})"
            ));
        }
    }
    if let TeardownPolicy::ProcessGroup { grace, kill_wait } = teardown {
        if grace.is_zero() && kill_wait.is_zero() {
            return Err(format!(
                "{family}.policy.teardown ProcessGroup requires non-zero grace or kill_wait"
            ));
        }
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn validate_non_empty_path(field: &str, path: &Path) -> Result<(), ProcessError> {
    if path.as_os_str().is_empty() {
        return Err(ProcessError::InvalidRequest(format!(
            "{field} must not be empty"
        )));
    }
    let s = path.to_string_lossy();
    if s.contains('\0') {
        return Err(ProcessError::InvalidRequest(format!(
            "{field} must not contain NUL bytes"
        )));
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn validate_non_empty_arg(field: &str, value: &str) -> Result<(), ProcessError> {
    if value.trim().is_empty() {
        return Err(ProcessError::InvalidRequest(format!(
            "{field} must not be empty or whitespace"
        )));
    }
    if value.contains('\0') {
        return Err(ProcessError::InvalidRequest(format!(
            "{field} must not contain NUL bytes"
        )));
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn validate_flag_safe_token(field: &str, value: &str) -> Result<(), ProcessError> {
    validate_non_empty_arg(field, value)?;
    if value.chars().any(char::is_whitespace) {
        return Err(ProcessError::InvalidRequest(format!(
            "{field} must not contain whitespace"
        )));
    }
    if value.starts_with('-') {
        return Err(ProcessError::InvalidRequest(format!(
            "{field} must not start with '-'"
        )));
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn validate_extra_args(field: &str, args: &[String]) -> Result<(), ProcessError> {
    for arg in args {
        if arg.contains('\0') {
            return Err(ProcessError::InvalidRequest(format!(
                "{field} must not contain NUL bytes"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_text_converts_lossily_from_process_response() {
        let resp = ProcessResponse {
            status: ExitStatus::Exited(2),
            stdout: vec![b'o', b'k', 0xff],
            stderr: b"warn\n".to_vec(),
            timed_out: true,
            stdout_truncated: true,
            stderr_truncated: false,
            cleanup_confirmed: true,
        };
        let text = BoundedText::from(resp);
        assert_eq!(text.status, ExitStatus::Exited(2));
        assert_eq!(text.stdout, "ok\u{FFFD}");
        assert_eq!(text.stderr, "warn\n");
        assert!(text.timed_out);
        assert!(text.stdout_truncated);
        assert!(!text.stderr_truncated);
        assert!(text.cleanup_confirmed);
    }
}
