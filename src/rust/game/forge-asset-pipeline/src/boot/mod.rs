//! Standard `boot` module for `forge-asset-pipeline`.
//!
//! Composition root owning `assembly`, pure `Config`, typed `BootError`, fixed
//! `GROUP_ID` and `*_BINDING` constants, repeatable `Factory` impls for FS,
//! rasterizer process, and `AssetCookService`, effect-free `register` /
//! `register_with` / `register_with_facade`, and `boot::memory` doubles.

pub mod assembly;
mod config;
#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;
mod registration;
#[cfg(test)]
mod tests;

pub use config::{BootError, Config};
pub use registration::{
    register, register_with, register_with_facade, FacadeFactories, Factories, FsFactory,
    GenericFactories, InjectedFactory, ProcessFactory, ServiceFactory, FS_BINDING, GROUP_ID,
    PROCESS_BINDING, SERVICE_BINDING,
};
