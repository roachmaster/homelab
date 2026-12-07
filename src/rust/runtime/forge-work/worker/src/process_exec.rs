//! Bounded subprocess execution behind `forge_core::io_client::IoClient`.
//!
//! Unifies the worker's and publication crate's bounded subprocess calls
//! (`CommandGitRunner`, `SystemCommandPort`, `consumer_cache::git`,
//! and `ProcessObserverExecute`) behind a single typed
//! `IoClient` contract with an explicit `EnvPolicy`, optional stdin, and
//! captured stdout/stderr, plus an effect-free `forge_core::bootstrap`
//! registrar for host composition.

use crate::worker::error::WorkerError;
use forge_clients::boot::{FacadeProvider, FACADE_BINDING};
use forge_clients::process::{
    EnvPolicy as UniversalEnvPolicy, ProcessError, ProcessRequest as UniversalProcessRequest,
    ProcessResponse, StdinPolicy, StdioPolicy, SystemProcessClient, TeardownPolicy, TimeoutPolicy,
    PROCESS_BINDING as CLIENT_PROCESS_BINDING,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::BTreeMap;
use std::time::Duration;

pub const PROCESS_EXEC_GROUP: &str = "forge.work_worker.process_exec";
pub const PROCESS_EXEC_BINDING: &str = "forge.work_worker.process_exec.client";

/// Explicit environment policy for a bounded subprocess invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvPolicy {
    /// Inherit the parent process environment unchanged.
    Inherit,
    /// Clear the environment, retain only allowlisted host keys, and set explicit overrides.
    Cleared {
        retain: Vec<String>,
        set: Vec<(String, String)>,
    },
}

/// Prepared request for one bounded subprocess execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRequest {
    pub argv: Vec<String>,
    pub timeout_seconds: u64,
    pub env: EnvPolicy,
    pub stdin: Option<Vec<u8>>,
}

impl ProcessRequest {
    pub fn inherited(argv: Vec<String>, timeout_seconds: u64) -> Self {
        Self {
            argv,
            timeout_seconds,
            env: EnvPolicy::Inherit,
            stdin: None,
        }
    }

    pub fn cleared(
        argv: Vec<String>,
        timeout_seconds: u64,
        retain: &[&str],
        set: &[(&str, &str)],
    ) -> Self {
        Self {
            argv,
            timeout_seconds,
            env: EnvPolicy::Cleared {
                retain: retain.iter().map(|key| (*key).to_string()).collect(),
                set: set
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect(),
            },
            stdin: None,
        }
    }

    pub fn with_stdin(mut self, input: Vec<u8>) -> Self {
        self.stdin = Some(input);
        self
    }
}

/// Captured exit status, stdout, and stderr bytes from a bounded subprocess execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Translate a worker `ProcessRequest` into a universal `forge_clients::process::ProcessRequest`.
pub fn to_universal_request(request: ProcessRequest) -> UniversalProcessRequest {
    let env = match request.env {
        EnvPolicy::Inherit => UniversalEnvPolicy::Inherit,
        EnvPolicy::Cleared { retain, set } => UniversalEnvPolicy::Cleared {
            retain,
            set: set.into_iter().collect::<BTreeMap<_, _>>(),
        },
    };
    let stdin = match request.stdin {
        Some(bytes) => StdinPolicy::Bytes(bytes),
        None => StdinPolicy::Null,
    };
    UniversalProcessRequest {
        argv: request.argv,
        cwd: None,
        env,
        stdin,
        stdio: StdioPolicy::Capture {
            max_stdout: None,
            max_stderr: None,
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(request.timeout_seconds.max(1))),
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    }
}

/// Execute a worker `ProcessRequest` through any universal process `IoClient`.
pub fn execute_with<C>(client: &C, request: ProcessRequest) -> Result<ProcessOutput, WorkerError>
where
    C: IoClient<
            Request = UniversalProcessRequest,
            Response = ProcessResponse,
            Error = ProcessError,
        > + ?Sized,
{
    if request.argv.first().is_none_or(|arg| arg.trim().is_empty()) {
        return Err(WorkerError::Protocol(
            "command argv must not be empty".to_string(),
        ));
    }
    let response = client
        .execute(to_universal_request(request))
        .map_err(|err| match err {
            ProcessError::TimedOut { .. } => {
                WorkerError::Protocol("command exceeded its time bound".to_string())
            }
            ProcessError::SpawnFailed { message, .. } => {
                WorkerError::Protocol(format!("command spawn failed: {message}"))
            }
            other => WorkerError::Protocol(other.to_string()),
        })?;
    Ok(ProcessOutput {
        exit_code: response.status.code().unwrap_or(-1),
        stdout: response.stdout,
        stderr: response.stderr,
    })
}

/// Facade-backed worker subprocess `IoClient` delegating to a `FacadeProvider`.
#[derive(Debug, Clone)]
pub struct FacadeProcessExec(FacadeProvider);

impl FacadeProcessExec {
    pub fn new(facade: FacadeProvider) -> Self {
        Self(facade)
    }
}

impl IoClient for FacadeProcessExec {
    type Request = ProcessRequest;
    type Response = ProcessOutput;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let client = self
            .0
            .process()
            .map_err(|err| WorkerError::Protocol(err.to_string()))?;
        execute_with(client.raw().as_ref(), request)
    }
}

/// Recipe for binding a [`FacadeProcessExec`] from a resolved [`FacadeProvider`].
#[derive(Debug, Default, Clone, Copy)]
pub struct FacadeProcessExecRecipe;

impl FacadeProcessExecRecipe {
    pub fn bind(&self, facade: FacadeProvider) -> FacadeProcessExec {
        FacadeProcessExec::new(facade)
    }
}

/// Concrete `IoClient` that executes bounded subprocesses through `forge-clients`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessExec;

impl IoClient for SystemProcessExec {
    type Request = ProcessRequest;
    type Response = ProcessOutput;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        execute_with(&SystemProcessClient::default(), request)
    }
}

/// Factory for `SystemProcessExec`. Creation is explicit and side-effect-free.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessExecFactory;

impl Factory<SystemProcessExec> for ProcessExecFactory {
    type Error = WorkerError;

    fn create(&self) -> Result<SystemProcessExec, Self::Error> {
        Ok(SystemProcessExec)
    }
}

/// Stage the worker's process-exec `IoClient` factory into a `PreparedGroup`.
pub fn register_process_exec() -> Result<PreparedGroup<ProcessExecFactory>, WorkerError> {
    Ok(PreparedGroup::new(
        PROCESS_EXEC_GROUP,
        &[PROCESS_EXEC_BINDING],
        &[],
        ProcessExecFactory,
    )
    .expect("fixed process-exec group identifiers are valid"))
}

/// Stage the worker's facade-bound process-exec recipe requiring `forge.clients.facade`
/// and `forge.clients.process` at `Registry::freeze()`.
pub fn register_process_exec_with_facade(
) -> Result<PreparedGroup<FacadeProcessExecRecipe>, WorkerError> {
    Ok(PreparedGroup::new(
        PROCESS_EXEC_GROUP,
        &[PROCESS_EXEC_BINDING],
        &[FACADE_BINDING, CLIENT_PROCESS_BINDING],
        FacadeProcessExecRecipe,
    )
    .expect("fixed process-exec facade group identifiers are valid"))
}

#[cfg(test)]
#[path = "process_exec_test.rs"]
mod tests;
