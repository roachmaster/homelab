//! Standard `boot` module for `forge-studio`.
//!
//! Wraps `store.rs` (`StudioStoreRequest` `IoClient`) and `artifact.rs`
//! (`StudioArtifactRequest` `IoClient`) behind `StoreFactory` and
//! `ArtifactFactory`, validates pure `Config`, exposes effect-free `register`
//! and `register_with`, and provides in-memory doubles under `boot::memory`.

mod config;
mod registration;
#[cfg(feature = "server")]
mod store;

#[cfg(test)]
mod tests;

#[cfg(feature = "server")]
pub use store::assemble_store;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use config::{BootError, Config};
#[cfg(feature = "server")]
pub use registration::{
    register, register_with_facade, FacadeFactories, Factories, PgStudioStoreClient, StoreFactory,
};
pub use registration::{
    register_with, ArtifactFactory, GenericFactories, InjectedFactory, StudioArtifactRequest,
    StudioArtifactResponse, StudioStoreRequest, StudioStoreResponse, SystemStudioArtifacts,
    ARTIFACT_BINDING, GROUP_ID, STORE_BINDING,
};
