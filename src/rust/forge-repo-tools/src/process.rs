//! Bounded subprocess `IoClient` adapter for `forge-repo-tools`, delegating
//! execution to `forge-process`.

use crate::error::RepoToolError;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use forge_process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};

/// Translate a `RepoProcRequest` into a universal `forge_process::ProcessRequest`.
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

/// Execute a `RepoProcRequest` through any universal `forge-process` `IoClient`.
pub fn execute_with<C>(
    client: &C,
    request: RepoProcRequest,
) -> Result<RepoProcResponse, RepoToolError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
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

/// Production bounded subprocess adapter implementing `IoClient` over `forge-process`.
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
mod tests {
    use super::*;
    use forge_process::boot::memory::MemoryProcessClient;
    use std::path::PathBuf;

    #[test]
    fn translates_captured_and_inherited_requests_over_memory_client() {
        let double = MemoryProcessClient::allowing_unbounded();
        double.push_exit(0, b"out\n", b"err\n");
        double.push_exit(2, b"", b"");

        let mut req = RepoProcRequest::captured("git", vec!["status".into()]);
        req.cwd = Some(PathBuf::from("/repo"));
        req.env_overrides.insert("GIT_PAGER".into(), "cat".into());

        let resp = execute_with(&double, req).unwrap();
        assert_eq!(resp.exit_code, 0);
        assert_eq!(resp.stdout, b"out\n");
        assert_eq!(resp.stderr, b"err\n");

        let mut inh = RepoProcRequest::captured("cargo", vec!["test".into()]);
        inh.inherit_stdio = true;
        let resp2 = execute_with(&double, inh).unwrap();
        assert_eq!(resp2.exit_code, 2);
        assert!(resp2.stdout.is_empty());

        let recorded = double.recorded_requests();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].argv, vec!["git", "status"]);
        assert_eq!(recorded[0].cwd, Some(PathBuf::from("/repo")));
        assert!(matches!(recorded[0].env, EnvPolicy::InheritWith(_)));
        assert_eq!(recorded[0].timeout, TimeoutPolicy::Unbounded);
        assert_eq!(recorded[1].stdin, StdinPolicy::Inherit);
        assert_eq!(recorded[1].stdio, StdioPolicy::Inherit);
    }
}
