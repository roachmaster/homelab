//! Standard `boot` module for `forge-studio`.
//!
//! Wraps `store.rs` (`StudioStoreRequest` `IoClient`) and `artifact.rs`
//! (`StudioArtifactRequest` `IoClient`) behind `StoreFactory` and
//! `ArtifactFactory`, validates pure `Config`, exposes effect-free `register`
//! and `register_with`, and provides in-memory doubles under `boot::memory`.

mod config;
mod registration;
mod store;

#[cfg(test)]
mod tests;

pub use store::assemble_store;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use config::{BootError, Config};
pub use registration::{
    register, register_with, register_with_facade, ArtifactFactory, FacadeFactories, Factories,
    GenericFactories, InjectedFactory, PgStudioStoreClient, StoreFactory, StudioArtifactRequest,
    StudioArtifactResponse, StudioStoreRequest, StudioStoreResponse, SystemStudioArtifacts,
    ARTIFACT_BINDING, GROUP_ID, STORE_BINDING,
};
