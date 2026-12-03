//! Standard `boot` module for `forge-mcp-host`.
//!
//! Wraps `LivePort` as an `IoClient` (`LiveIoClient`) behind `LiveClientFactory`,
//! stages `ServerRecipe` requiring `forge.mcp.mission_control`, provides
//! `assemble` using `Registry + Singleton`, and supports `register_with` and
//! `boot::memory` over `FakePort`.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    assemble, assemble_with_reads, register, register_with, BootError, Config, Factories,
    GenericFactories, InjectedClientFactory, LiveClientFactory, LiveIoClient, ServerFactory,
    ServerRecipe, GROUP_ID, LIVE_CLIENT_BINDING, SERVER_BINDING,
};

#[cfg(test)]
#[path = "tests/live_reads.rs"]
mod live_read_tests;
