//! Standard `boot` module for `forge-clients::process`.
//!
//! Exposes fixed `GROUP_ID` and `BOUNDED_BINDING` constants, pure `Config`,
//! typed `BootError`, repeatable `BoundedProcessFactory`, `Factories`,
//! effect-free `register` / `register_with`, and in-memory doubles under
//! `boot::memory`.

use super::system::SystemProcessClient;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::time::Duration;

pub const GROUP_ID: &str = "forge.process";
pub const BOUNDED_BINDING: &str = "forge.process.bounded";

/// Pure startup configuration for `forge-clients::process`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// Whether `TimeoutPolicy::Unbounded` is permitted. Defaults to `false` so
    /// daemon hosts fail closed on unbounded waits unless explicitly opted in.
    pub allow_unbounded: bool,
    /// Optional upper bound on captured stdout/stderr bytes per stream.
    pub max_capture_bytes: Option<usize>,
    /// Optional upper bound on `TimeoutPolicy::Bounded` durations.
    pub max_timeout: Option<Duration>,
}

impl Config {
    /// Configuration allowing explicit `TimeoutPolicy::Unbounded` requests
    /// (appropriate for CLI/build tools).
    pub const fn allow_unbounded() -> Self {
        Self {
            allow_unbounded: true,
            max_capture_bytes: None,
            max_timeout: None,
        }
    }

    /// Pure freeze-time validation. Performs zero I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        if self.max_capture_bytes == Some(0) {
            return Err(BootError::Configuration(
                "max_capture_bytes must not be Some(0)".into(),
            ));
        }
        if self.max_timeout == Some(Duration::ZERO) {
            return Err(BootError::Configuration(
                "max_timeout must not be Some(Duration::ZERO)".into(),
            ));
        }
        Ok(())
    }
}

/// Typed startup failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "process configuration error: {msg}"),
            Self::Registration(err) => write!(f, "process registration error: {err}"),
            Self::Construction(msg) => write!(f, "process construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}

/// Repeatable `Factory` producing the selected bounded process `IoClient`.
#[derive(Clone, Debug)]
pub struct BoundedProcessFactory<C = SystemProcessClient> {
    client: C,
}

impl<C> BoundedProcessFactory<C> {
    pub fn new(client: C) -> Self {
        Self { client }
    }
}

impl<C: Clone> Factory<C> for BoundedProcessFactory<C> {
    type Error = BootError;

    fn create(&self) -> Result<C, Self::Error> {
        Ok(self.client.clone())
    }
}

/// Factory bundle staged by `process::boot::register*`.
#[derive(Clone, Debug)]
pub struct Factories<C = SystemProcessClient> {
    pub bounded: BoundedProcessFactory<C>,
}

/// Effect-free registrar staging the production `SystemProcessClient`.
pub fn register(
    config: Config,
) -> Result<PreparedGroup<Factories<SystemProcessClient>>, BootError> {
    config.validate()?;
    let client = SystemProcessClient::new(config.clone());
    register_with(config, client)
}

/// Effect-free registrar staging a caller-supplied bounded process client
/// (for example `boot::memory::MemoryProcessClient`).
pub fn register_with<C>(
    config: Config,
    client: C,
) -> Result<PreparedGroup<Factories<C>>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[BOUNDED_BINDING],
        &[],
        Factories {
            bounded: BoundedProcessFactory::new(client),
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    //! In-memory test double for `forge-clients::process`.

    use super::super::types::{ExitStatus, ProcessError, ProcessRequest, ProcessResponse};
    use super::{register_with, BootError, Config, Factories};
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
}
