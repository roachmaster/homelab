//! Bounded subprocess `IoClient` adapter for `forge-repo-tools`, delegating
//! execution to `forge-clients`.

use crate::error::RepoToolError;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_clients::boot::FacadeProvider;
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

/// Translate a `RepoProcRequest` into a universal `forge_clients::process::ProcessRequest`.
pub fn to_universal_request(request: RepoProcRequest) -> ProcessRequest {
    let mut argv = Vec::with_capacity(1 + request.args.len());
    argv.push(request.program);
    argv.extend(request.args);

    let env = if request.env_overrides.is_empty() {
        EnvPolicy::Inherit
    } else {
        EnvPolicy::InheritWith(request.env_overrides)
    };

    let (stdin, stdio) = if request.inherit_stdio {
        (StdinPolicy::Inherit, StdioPolicy::Inherit)
    } else {
        (
            StdinPolicy::Null,
            StdioPolicy::Capture {
                max_stdout: None,
                max_stderr: None,
                discard_stderr: false,
            },
        )
    };

    ProcessRequest {
        argv,
        cwd: request.cwd,
        env,
        stdin,
        stdio,
        timeout: TimeoutPolicy::Unbounded,
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    }
}

/// Execute a `RepoProcRequest` through any universal process `IoClient`.
pub fn execute_with<C>(
    client: &C,
    request: RepoProcRequest,
) -> Result<RepoProcResponse, RepoToolError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + ?Sized,
{
    if request.program.trim().is_empty() {
        return Err(RepoToolError::Process("empty program name".into()));
    }
    let program = request.program.clone();
    let inherit_stdio = request.inherit_stdio;
    let resp = client
        .execute(to_universal_request(request))
        .map_err(|err| RepoToolError::Process(format!("spawn {program}: {err}")))?;
    Ok(RepoProcResponse {
        exit_code: resp.status.code().unwrap_or(-1),
        stdout: if inherit_stdio {
            Vec::new()
        } else {
            resp.stdout
        },
        stderr: if inherit_stdio {
            Vec::new()
        } else {
            resp.stderr
        },
    })
}

/// Facade-backed bounded subprocess adapter implementing `IoClient` over `FacadeProvider`.
#[derive(Clone, Debug)]
pub struct FacadeRepoProcess(FacadeProvider);

impl FacadeRepoProcess {
    pub fn new(facade: FacadeProvider) -> Self {
        Self(facade)
    }
}

impl IoClient for FacadeRepoProcess {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let client = self
            .0
            .process()
            .map_err(|err| RepoToolError::Process(err.to_string()))?;
        execute_with(client.raw().as_ref(), request)
    }
}

/// Production bounded subprocess adapter implementing `IoClient` over `forge-clients`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRepoProcess;

impl IoClient for SystemRepoProcess {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        execute_with(&SystemProcessClient::allowing_unbounded(), request)
    }
}

#[cfg(test)]
#[path = "process_test.rs"]
mod tests;
