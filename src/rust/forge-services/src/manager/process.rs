//! Process `IoClient` adapter for `forge-services` commands.
//!
//! Non-zero exit is an error, matching services.py `check=True`.

use super::{error, ServiceError};
use forge_clients::boot::FacadeProvider;
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

/// Build the universal `forge-process` request for a `forge-services` command.
pub fn subprocess_request(argv: &[String]) -> ProcessRequest {
    ProcessRequest {
        argv: argv.to_vec(),
        cwd: None,
        env: EnvPolicy::Inherit,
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

/// Run a `forge-services` subprocess through any universal process `IoClient`.
pub fn subprocess_run_with<C>(client: &C, argv: &[String]) -> Result<String, ServiceError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + ?Sized,
{
    let response = client
        .execute(subprocess_request(argv))
        .map_err(|err| error(err.to_string()))?;
    if !response.status.success() {
        return Err(error(format!(
            "Command {} exited with {}",
            argv.join(" "),
            response.status
        )));
    }
    Ok(String::from_utf8_lossy(&response.stdout).into_owned())
}

/// Run a `forge-services` subprocess through the core process facade.
pub fn subprocess_run_with_facade(
    facade: &FacadeProvider,
    argv: &[String],
) -> Result<String, ServiceError> {
    let client = facade.process().map_err(|err| error(err.to_string()))?;
    subprocess_run_with(client.raw().as_ref(), argv)
}

pub fn subprocess_run(argv: &[String]) -> Result<String, ServiceError> {
    subprocess_run_with(&SystemProcessClient::allowing_unbounded(), argv)
}
