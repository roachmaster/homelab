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
pub mod memory;
