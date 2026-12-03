//! In-memory test double for `forge-clients::process`.

use super::{register_with, BootError, Config, Factories};
use crate::process::modules::types::{ExitStatus, ProcessError, ProcessRequest, ProcessResponse};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Default)]
struct MemoryState {
    queue: VecDeque<Result<ProcessResponse, ProcessError>>,
    recorded: Vec<ProcessRequest>,
}

/// FIFO scripted in-memory `IoClient` double for `ProcessRequest`.
///
/// Always runs `ProcessRequest::validate(&self.config)` BEFORE popping a
/// scripted response so invalid requests fail identically in memory and in
/// production without consuming scripted entries.
#[derive(Clone, Debug)]
pub struct MemoryProcessClient {
    config: Config,
    state: Arc<Mutex<MemoryState>>,
}

impl Default for MemoryProcessClient {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryProcessClient {
    /// Create a memory double using `Config::default()` (`allow_unbounded: false`).
    pub fn new() -> Self {
        Self::with_config(Config::default())
    }

    /// Create a memory double enforcing the supplied `Config`.
    pub fn with_config(config: Config) -> Self {
        Self {
            config,
            state: Arc::new(Mutex::new(MemoryState::default())),
        }
    }

    /// Create a memory double permitting explicit `TimeoutPolicy::Unbounded`.
    pub fn allowing_unbounded() -> Self {
        Self::with_config(Config::allow_unbounded())
    }

    /// Inspect the active configuration enforced by this double.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Enqueue a complete `ProcessResponse`.
    pub fn push_response(&self, response: ProcessResponse) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queue
            .push_back(Ok(response));
    }

    /// Convenience helper to enqueue a normal exit response.
    pub fn push_exit(&self, code: i32, stdout: impl Into<Vec<u8>>, stderr: impl Into<Vec<u8>>) {
        self.push_response(ProcessResponse::completed(
            ExitStatus::Exited(code),
            stdout.into(),
            stderr.into(),
        ));
    }

    /// Enqueue a `ProcessError::TimedOut` result.
    pub fn push_timeout(&self, elapsed: Duration, cleanup_confirmed: bool) {
        self.push_error(ProcessError::TimedOut {
            elapsed,
            cleanup_confirmed,
        });
    }

    /// Enqueue a truncated `ProcessResponse`.
    pub fn push_truncated(
        &self,
        status: ExitStatus,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        stdout_truncated: bool,
        stderr_truncated: bool,
    ) {
        self.push_response(ProcessResponse {
            status,
            stdout,
            stderr,
            timed_out: false,
            stdout_truncated,
            stderr_truncated,
            cleanup_confirmed: true,
        });
    }

    /// Enqueue an arbitrary `ProcessError`.
    pub fn push_error(&self, error: ProcessError) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queue
            .push_back(Err(error));
    }

    /// Return all validated requests observed by this double, in order.
    pub fn recorded_requests(&self) -> Vec<ProcessRequest> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded
            .clone()
    }

    /// Return the number of remaining scripted responses.
    pub fn remaining_responses(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queue
            .len()
    }
}

impl IoClient for MemoryProcessClient {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        request.validate(&self.config)?;
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.recorded.push(request.clone());
        guard.queue.pop_front().ok_or_else(|| {
            ProcessError::Io(format!(
                "MemoryProcessClient queue exhausted for argv {:?}",
                request.argv
            ))
        })?
    }
}

/// Stage `MemoryProcessClient` through `process::boot::register_with`.
pub fn register(
    config: Config,
    client: MemoryProcessClient,
) -> Result<PreparedGroup<Factories<MemoryProcessClient>>, BootError> {
    register_with(config, client)
}
