//! Headless browser QA driver `IoClient` adapter delegating bounded timeout
//! and graceful `SIGTERM` -> grace -> `SIGKILL` process-group teardown to
//! `forge-process` as `TeardownPolicy` data (no spawned `kill` binary).

use crate::error::RepoToolError;
use crate::ports::{QaDriverOutcome, QaDriverRequest};
use forge_core::io_client::IoClient;
use forge_process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use std::time::Duration;

pub const GRACE_SECS: u64 = 60;
pub const KILL_WAIT_SECS: u64 = 10;

/// Translate a `QaDriverRequest` into a universal `forge_process::ProcessRequest`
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

/// Execute a `QaDriverRequest` through any universal `forge-process` `IoClient`.
pub fn execute_with<C>(
    client: &C,
    request: QaDriverRequest,
) -> Result<QaDriverOutcome, RepoToolError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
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

/// Production browser QA driver adapter implementing `IoClient` over `forge-process`.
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
mod tests {
    use super::*;
    use forge_process::boot::memory::MemoryProcessClient;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn sample_qa_request() -> QaDriverRequest {
        QaDriverRequest {
            script: PathBuf::from("/repo/journey.mjs"),
            assets: PathBuf::from("/repo/assets"),
            agent: PathBuf::from("/repo/agent"),
            fixture: PathBuf::from("/repo/fixture"),
            browser_output: PathBuf::from("/tmp/qa"),
            env_overrides: BTreeMap::from([("HEADLESS".into(), "1".into())]),
            timeout_secs: 120,
        }
    }

    #[test]
    fn encodes_process_group_teardown_data_and_maps_all_outcomes() {
        let double = MemoryProcessClient::new();
        double.push_exit(0, b"", b"");
        double.push_exit(1, b"", b"");
        double.push_timeout(Duration::from_secs(120), true);
        double.push_timeout(Duration::from_secs(120), false);

        assert_eq!(
            execute_with(&double, sample_qa_request()).unwrap(),
            QaDriverOutcome::Passed
        );
        assert_eq!(
            execute_with(&double, sample_qa_request()).unwrap(),
            QaDriverOutcome::DriverFailed
        );
        assert_eq!(
            execute_with(&double, sample_qa_request()).unwrap(),
            QaDriverOutcome::DriverDeadline
        );
        assert_eq!(
            execute_with(&double, sample_qa_request()).unwrap(),
            QaDriverOutcome::DriverKilledCleanupUnconfirmed
        );

        let recorded = double.recorded_requests();
        assert_eq!(recorded.len(), 4);
        assert_eq!(
            recorded[0].argv,
            vec![
                "node",
                "/repo/journey.mjs",
                "/repo/assets",
                "/repo/agent",
                "/repo/fixture",
                "/tmp/qa",
            ]
        );
        assert_eq!(recorded[0].stdin, StdinPolicy::Null);
        assert_eq!(recorded[0].stdio, StdioPolicy::Inherit);
        assert_eq!(
            recorded[0].timeout,
            TimeoutPolicy::Bounded(Duration::from_secs(120))
        );
        assert_eq!(
            recorded[0].teardown,
            TeardownPolicy::ProcessGroup {
                grace: Duration::from_secs(GRACE_SECS),
                kill_wait: Duration::from_secs(KILL_WAIT_SECS),
            }
        );
    }
}
