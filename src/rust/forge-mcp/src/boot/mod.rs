//! Standard `boot` contract module for `forge-mcp`.
//!
//! `forge-mcp` is a pure contract crate: it owns `MISSION_CONTROL_BINDING`,
//! defines the `IoClient` request/response/error contract over `McRequest`,
//! `McResponse`, and `McError`, and exports an in-memory `boot::memory::FakePort`
//! double without any production transport or SQL adapter.

use crate::contract::{McError, McRequest, McResponse};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;

pub const GROUP_ID: &str = "forge.mcp";
pub const MISSION_CONTROL_BINDING: &str = "forge.mcp.mission_control";

pub type MissionControlRequest = McRequest;
pub type MissionControlResponse = McResponse;
pub type MissionControlError = McError;

/// Pure startup configuration for `forge-mcp` consumers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub default_events_limit: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_events_limit: 50,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), BootError> {
        if !(1..=500).contains(&self.default_events_limit) {
            return Err(BootError::Configuration(
                "default_events_limit must be within 1..=500".into(),
            ));
        }
        Ok(())
    }
}

/// Typed boot failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "mcp configuration error: {msg}"),
            Self::Registration(err) => write!(f, "mcp registration error: {err}"),
            Self::Construction(msg) => write!(f, "mcp construction error: {msg}"),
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

/// Repeatable `Factory` for an injected Mission Control `IoClient`.
#[derive(Clone, Debug)]
pub struct ClientFactory<C> {
    client: C,
    fail_on_create: bool,
}

impl<C: Clone> Factory<C> for ClientFactory<C> {
    type Error = BootError;

    fn create(&self) -> Result<C, Self::Error> {
        if self.fail_on_create {
            return Err(BootError::Construction(
                "mission control client construction failed".into(),
            ));
        }
        Ok(self.client.clone())
    }
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct Factories<C> {
    pub mission_control: ClientFactory<C>,
}

/// Stage any `IoClient` implementing the Mission Control contract under `MISSION_CONTROL_BINDING`.
pub fn register_with<C>(config: Config, client: C) -> Result<PreparedGroup<Factories<C>>, BootError>
where
    C: IoClient<Request = McRequest, Response = McResponse, Error = McError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[MISSION_CONTROL_BINDING],
        &[],
        Factories {
            mission_control: ClientFactory {
                client,
                fail_on_create: false,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

#[cfg(test)]
mod tests;
