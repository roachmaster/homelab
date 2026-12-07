//! Standard `boot` module for `forge-mcp-host`.
//!
//! Wraps `LivePort` as an `IoClient` (`LiveIoClient`) behind `LiveClientFactory`,
//! stages `ServerRecipe` requiring `forge.mcp.mission_control`, provides
//! `assemble` using `Registry + Singleton`, and supports `register_with` and
//! `boot::memory` over `FakePort`.

mod config;
#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;
mod registration;

#[cfg(test)]
mod tests;

pub use config::{BootError, Config};
pub use registration::{
    assemble, assemble_with_reads, register, register_with, Factories, GenericFactories,
    InjectedClientFactory, LiveClientFactory, LiveIoClient, ServerFactory, ServerRecipe, GROUP_ID,
    LIVE_CLIENT_BINDING, SERVER_BINDING,
};
