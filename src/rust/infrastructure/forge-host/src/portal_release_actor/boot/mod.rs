//! Standard `boot` module for `forge-portal-release-actor`.
//!
//! Wraps `SystemPort` (`SystemRequest` / `SystemResponse`) and portal health
//! probing (`ProbeRequest` / `ProbeResponse`) behind `IoClient` ports and
//! `Factory` impls, enforces `forge.clients.process` on facade wiring, and exports
//! `boot::memory::FakeSystem` and `MemoryProbe`.

mod registration;

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register, register_with, register_with_facade, ActorFactory, ActorHandle, ActorRecipe,
    BootError, Config, FacadeFactories, FacadeSystemIoClient, Factories, GenericFactories,
    InjectedFactory, ProbeFactory, ProbeRequest, ProbeResponse, SystemFactory, SystemIoClient,
    SystemRequest, SystemResponse, TcpProbeClient, ACTOR_BINDING, GROUP_ID, PROBE_BINDING,
    SYSTEM_BINDING,
};
