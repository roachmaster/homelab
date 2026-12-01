//! Bounded subprocess `IoClient` adapter for `forge-doc-tools`, delegating
//! execution to `forge-clients`.

use crate::ports::{DocError, DocProcRequest, DocProcResponse};
use forge_clients::boot::FacadeProvider;
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

/// Translate a `DocProcRequest` into a universal `forge_clients::process::ProcessRequest`.
pub fn to_universal_request(request: DocProcRequest) -> ProcessRequest {
    let mut argv = Vec::with_capacity(1 + request.args.len());
    argv.push(request.program);
    argv.extend(request.args);

    let env = if request.env_overrides.is_empty() {
        EnvPolicy::Inherit
    } else {
        EnvPolicy::InheritWith(request.env_overrides)
    };

    ProcessRequest {
        argv,
        cwd: None,
        env,
        stdin: StdinPolicy::Null,
        stdio: StdioPolicy::Capture {
            max_stdout: None,
            max_stderr: None,
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Unbounded,
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    }
}

/// Execute a `DocProcRequest` through any universal `forge-clients::process` `IoClient`.
pub fn execute_with<C>(client: &C, request: DocProcRequest) -> Result<DocProcResponse, DocError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + ?Sized,
{
    if request.program.trim().is_empty() {
        return Err(DocError::Process("empty program name".into()));
    }
    let program = request.program.clone();
    let resp = client
        .execute(to_universal_request(request))
        .map_err(|err| DocError::Process(format!("spawn {program}: {err}")))?;
    Ok(DocProcResponse {
        exit_code: resp.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&resp.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&resp.stderr).into_owned(),
    })
}

/// Boot-selected bounded subprocess `IoClient` backed by a `forge-clients` [`FacadeProvider`].
#[derive(Clone, Debug)]
pub struct FacadeDocProcess(FacadeProvider);

impl FacadeDocProcess {
    pub fn new(facade: FacadeProvider) -> Self {
        Self(facade)
    }
}

impl IoClient for FacadeDocProcess {
    type Request = DocProcRequest;
    type Response = DocProcResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let process = self
            .0
            .process()
            .map_err(|err| DocError::Process(err.to_string()))?;
        execute_with(process.raw().as_ref(), request)
    }
}

/// Production bounded subprocess adapter implementing `IoClient` over `forge-clients`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDocProcess;

impl IoClient for SystemDocProcess {
    type Request = DocProcRequest;
    type Response = DocProcResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        execute_with(&SystemProcessClient::allowing_unbounded(), request)
    }
}

#[cfg(test)]
#[path = "process_test.rs"]
mod tests;
