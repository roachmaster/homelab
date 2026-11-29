//! Bounded subprocess `IoClient` adapter for `forge-doc-tools`, delegating
//! execution to `forge-process`.

use crate::ports::{DocError, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use forge_process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};

/// Translate a `DocProcRequest` into a universal `forge_process::ProcessRequest`.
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

/// Execute a `DocProcRequest` through any universal `forge-process` `IoClient`.
pub fn execute_with<C>(client: &C, request: DocProcRequest) -> Result<DocProcResponse, DocError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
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

/// Production bounded subprocess adapter implementing `IoClient` over `forge-process`.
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
mod tests {
    use super::*;
    use forge_process::boot::memory::MemoryProcessClient;
    use std::collections::BTreeMap;

    #[test]
    fn translates_doc_process_request_over_memory_client() {
        let double = MemoryProcessClient::allowing_unbounded();
        double.push_exit(0, b"rendered", b"");

        let req = DocProcRequest {
            program: "pandoc".into(),
            args: vec!["--version".into()],
            env_overrides: BTreeMap::from([("LC_ALL".into(), "C".into())]),
        };
        let resp = execute_with(&double, req).unwrap();
        assert_eq!(resp.exit_code, 0);
        assert_eq!(resp.stdout, "rendered");

        let recorded = double.recorded_requests();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].argv, vec!["pandoc", "--version"]);
        assert!(matches!(recorded[0].env, EnvPolicy::InheritWith(_)));
        assert_eq!(recorded[0].timeout, TimeoutPolicy::Unbounded);
    }
}
