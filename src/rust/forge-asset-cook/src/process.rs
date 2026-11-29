//! Bounded subprocess `IoClient` adapter for `forge-asset-cook`, delegating
//! execution to `forge-process`.

use crate::error::CookError;
use crate::ports::{RasterProcRequest, RasterProcResponse};
use forge_core::io_client::IoClient;
use forge_process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};

/// Translate a `RasterProcRequest` into a universal `forge_process::ProcessRequest`.
pub fn to_universal_request(request: RasterProcRequest) -> ProcessRequest {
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

/// Execute a `RasterProcRequest` through any universal `forge-process` `IoClient`.
pub fn execute_with<C>(
    client: &C,
    request: RasterProcRequest,
) -> Result<RasterProcResponse, CookError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    if request.program.trim().is_empty() {
        return Err(CookError::Process("empty program name".into()));
    }
    let program = request.program.clone();
    let resp = client
        .execute(to_universal_request(request))
        .map_err(|err| CookError::Process(format!("spawn {program}: {err}")))?;
    Ok(RasterProcResponse {
        exit_code: resp.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&resp.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&resp.stderr).into_owned(),
    })
}

/// Production bounded subprocess adapter implementing `IoClient` over `forge-process`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRasterProcess;

impl IoClient for SystemRasterProcess {
    type Request = RasterProcRequest;
    type Response = RasterProcResponse;
    type Error = CookError;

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
    fn translates_raster_process_request_over_memory_client() {
        let double = MemoryProcessClient::allowing_unbounded();
        double.push_exit(0, b"png-ok", b"");

        let req = RasterProcRequest {
            program: "rsvg-convert".into(),
            args: vec!["-w".into(), "64".into()],
            env_overrides: BTreeMap::new(),
        };
        let resp = execute_with(&double, req).unwrap();
        assert_eq!(resp.exit_code, 0);
        assert_eq!(resp.stdout, "png-ok");

        let recorded = double.recorded_requests();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].argv, vec!["rsvg-convert", "-w", "64"]);
        assert_eq!(recorded[0].env, EnvPolicy::Inherit);
        assert_eq!(recorded[0].timeout, TimeoutPolicy::Unbounded);
    }
}
