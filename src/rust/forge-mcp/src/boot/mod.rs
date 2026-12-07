//! Standard `boot` contract module for `forge-mcp`.
//!
//! `forge-mcp` is a pure contract crate: it owns `MISSION_CONTROL_BINDING`,
//! defines the `IoClient` request/response/error contract over `McRequest`,
//! `McResponse`, and `McError`, and exports an in-memory `boot::memory::FakePort`
//! double without any production transport or SQL adapter.

mod config;
mod error;
mod factory;
mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

#[cfg(test)]
mod tests;

pub use config::Config;
pub use error::BootError;
pub use factory::{ClientFactory, Factories};
pub use registration::{
    register_with, MissionControlError, MissionControlRequest, MissionControlResponse, GROUP_ID,
    MISSION_CONTROL_BINDING,
};
