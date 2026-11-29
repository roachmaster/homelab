//! Streaming headless browser QA driver `IoClient` adapter with bounded deadline
//! and graceful `SIGTERM` -> grace -> `SIGKILL` teardown.

use crate::error::RepoToolError;
use crate::ports::{QaDriverOutcome, QaDriverRequest};
use forge_core::io_client::IoClient;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const GRACE_SECS: u64 = 60;
const KILL_WAIT_SECS: u64 = 10;

/// Production browser QA driver adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemQaDriver;

impl IoClient for SystemQaDriver {
    type Request = QaDriverRequest;
    type Response = QaDriverOutcome;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut cmd = Command::new("node");
        cmd.arg(&request.script)
            .arg(&request.assets)
            .arg(&request.agent)
            .arg(&request.fixture)
            .arg(&request.browser_output)
            .stdin(Stdio::null());
        for (k, v) in &request.env_overrides {
            cmd.env(k, v);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| RepoToolError::Process(format!("spawn node browser driver: {e}")))?;

        let deadline = Instant::now() + Duration::from_secs(request.timeout_secs.max(1));
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return Ok(if status.success() {
                        QaDriverOutcome::Passed
                    } else {
                        QaDriverOutcome::DriverFailed
                    });
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let clean = stop_driver_child(&mut child);
                        return Ok(if clean {
                            QaDriverOutcome::DriverDeadline
                        } else {
                            QaDriverOutcome::DriverKilledCleanupUnconfirmed
                        });
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                Err(e) => {
                    let _ = stop_driver_child(&mut child);
                    return Err(RepoToolError::Process(format!("wait browser driver: {e}")));
                }
            }
        }
    }
}

fn stop_driver_child(child: &mut Child) -> bool {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return true;
    }

    // Ask the child gracefully first so its own cleanup handler can stop detached fixtures.
    #[cfg(unix)]
    {
        let pid = child.id().to_string();
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    let grace_deadline = Instant::now() + Duration::from_secs(GRACE_SECS);
    while Instant::now() < grace_deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }

    let _ = child.kill();
    let kill_deadline = Instant::now() + Duration::from_secs(KILL_WAIT_SECS);
    while Instant::now() < kill_deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}
