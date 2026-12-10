//! Bounded subprocess `IoClient` port for Mac mini Drive packet execution.
//!
//! Routes every git and candidate-verification subprocess through
//! `forge_clients::process::SystemProcessClient` under `EnvPolicy::Cleared` with bounded
//! stdio capture and `TeardownPolicy::KillChild` (zero direct OS process spawns).

use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, StdinPolicy, StdioPolicy, SystemProcessClient,
    TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

const MAX_CAPTURE_BYTES: usize = 256 * 1024;
const RETAINED_HOST_ENV: [&str; 6] = ["HOME", "LANG", "PATH", "SSH_AUTH_SOCK", "TMPDIR", "USER"];

/// Prepared bounded subprocess request with explicit working directory and cleared environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveIngestCommandRequest {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub timeout_secs: u64,
    pub env_overrides: BTreeMap<String, String>,
    pub stdin: Option<Vec<u8>>,
}

impl DriveIngestCommandRequest {
    pub fn sanitized(
        argv: Vec<String>,
        cwd: Option<PathBuf>,
        timeout_secs: u64,
        git_ssh_command: Option<&str>,
    ) -> Self {
        let mut env_overrides = BTreeMap::from([
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("LC_ALL".into(), "C.UTF-8".into()),
        ]);
        if let Some(ssh_cmd) = git_ssh_command {
            env_overrides.insert("GIT_SSH_COMMAND".into(), ssh_cmd.to_string());
        }
        Self {
            argv,
            cwd,
            timeout_secs,
            env_overrides,
            stdin: None,
        }
    }

    pub fn with_stdin(mut self, bytes: Vec<u8>) -> Self {
        self.stdin = Some(bytes);
        self
    }

    pub fn to_universal(&self) -> ProcessRequest {
        let stdin = match &self.stdin {
            Some(bytes) => StdinPolicy::Bytes(bytes.clone()),
            None => StdinPolicy::Null,
        };
        ProcessRequest {
            argv: self.argv.clone(),
            cwd: self.cwd.clone(),
            env: EnvPolicy::Cleared {
                retain: RETAINED_HOST_ENV.iter().map(|k| (*k).to_string()).collect(),
                set: self.env_overrides.clone(),
            },
            stdin,
            stdio: StdioPolicy::Capture {
                max_stdout: Some(MAX_CAPTURE_BYTES),
                max_stderr: Some(MAX_CAPTURE_BYTES),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(self.timeout_secs.max(1))),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        }
    }
}

/// Captured exit status and bounded stdout/stderr streams from a pod command step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveIngestCommandOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Production `IoClient` adapter delegating to `forge_clients::process::SystemProcessClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDriveIngestProcess;

impl IoClient for SystemDriveIngestProcess {
    type Request = DriveIngestCommandRequest;
    type Response = DriveIngestCommandOutput;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if request.argv.first().is_none_or(|arg| arg.trim().is_empty()) {
            return Err("command argv must not be empty".into());
        }
        let response = SystemProcessClient::default()
            .execute(request.to_universal())
            .map_err(|err| match err {
                ProcessError::TimedOut { .. } => "command exceeded its configured timeout".into(),
                ProcessError::SpawnFailed { message, .. } => {
                    format!("command spawn failed: {message}")
                }
                other => other.to_string(),
            })?;
        Ok(DriveIngestCommandOutput {
            exit_code: response.status.code().unwrap_or(-1),
            stdout: response.stdout,
            stderr: response.stderr,
        })
    }
}
