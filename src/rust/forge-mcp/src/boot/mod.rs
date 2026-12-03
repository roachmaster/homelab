//! Standard `boot` contract module for `forge-mcp`.
//!
//! `forge-mcp` is a pure contract crate: it owns `MISSION_CONTROL_BINDING`,
//! defines the `IoClient` request/response/error contract over `McRequest`,
//! `McResponse`, and `McError`, and exports an in-memory `boot::memory::FakePort`
//! double without any production transport or SQL adapter.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register_with, BootError, ClientFactory, Config, Factories, MissionControlError,
    MissionControlRequest, MissionControlResponse, GROUP_ID, MISSION_CONTROL_BINDING,
};
