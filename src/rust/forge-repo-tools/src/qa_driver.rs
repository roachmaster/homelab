//! Headless browser QA driver `IoClient` adapter delegating bounded timeout
//! and graceful `SIGTERM` -> grace -> `SIGKILL` process-group teardown to
//! `forge-clients::process` as `TeardownPolicy` data (no spawned `kill` binary).

use crate::error::RepoToolError;
use crate::ports::{QaDriverOutcome, QaDriverRequest};
use forge_clients::boot::FacadeProvider;
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use std::time::Duration;

pub const GRACE_SECS: u64 = 60;
pub const KILL_WAIT_SECS: u64 = 10;

/// Translate a `QaDriverRequest` into a universal `forge_clients::process::ProcessRequest`
/// with explicit `TeardownPolicy::ProcessGroup` data.
pub fn to_universal_request(request: &QaDriverRequest) -> ProcessRequest {
    let env = if request.env_overrides.is_empty() {
        EnvPolicy::Inherit
    } else {
        EnvPolicy::InheritWith(request.env_overrides.clone())
    };
    ProcessRequest {
        argv: vec![
            "node".to_string(),
            request.script.to_string_lossy().into_owned(),
            request.assets.to_string_lossy().into_owned(),
            request.agent.to_string_lossy().into_owned(),
            request.fixture.to_string_lossy().into_owned(),
            request.browser_output.to_string_lossy().into_owned(),
        ],
        cwd: None,
        env,
        stdin: StdinPolicy::Null,
        stdio: StdioPolicy::Inherit,
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(request.timeout_secs.max(1))),
        teardown: TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(GRACE_SECS),
            kill_wait: Duration::from_secs(KILL_WAIT_SECS),
        },
        credentials: None,
    }
}

/// Execute a `QaDriverRequest` through any universal process `IoClient`.
pub fn execute_with<C>(
    client: &C,
    request: QaDriverRequest,
) -> Result<QaDriverOutcome, RepoToolError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + ?Sized,
{
    match client.execute(to_universal_request(&request)) {
        Ok(resp) => Ok(if resp.status.success() {
            QaDriverOutcome::Passed
        } else {
            QaDriverOutcome::DriverFailed
        }),
        Err(ProcessError::TimedOut {
            cleanup_confirmed: true,
            ..
        }) => Ok(QaDriverOutcome::DriverDeadline),
        Err(ProcessError::TimedOut {
            cleanup_confirmed: false,
            ..
        }) => Ok(QaDriverOutcome::DriverKilledCleanupUnconfirmed),
        Err(err) => Err(RepoToolError::Process(format!("browser driver: {err}"))),
    }
}

/// Facade-backed browser QA driver adapter implementing `IoClient` over `FacadeProvider`.
#[derive(Clone, Debug)]
pub struct FacadeQaDriver(FacadeProvider);

impl FacadeQaDriver {
    pub fn new(facade: FacadeProvider) -> Self {
        Self(facade)
    }
}

impl IoClient for FacadeQaDriver {
    type Request = QaDriverRequest;
    type Response = QaDriverOutcome;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let client = self
            .0
            .process()
            .map_err(|err| RepoToolError::Process(err.to_string()))?;
        execute_with(client.raw().as_ref(), request)
    }
}

/// Production browser QA driver adapter implementing `IoClient` over `forge-clients`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemQaDriver;

impl IoClient for SystemQaDriver {
    type Request = QaDriverRequest;
    type Response = QaDriverOutcome;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        execute_with(&SystemProcessClient::default(), request)
    }
}

#[cfg(test)]
#[path = "qa_driver_test.rs"]
mod tests;
