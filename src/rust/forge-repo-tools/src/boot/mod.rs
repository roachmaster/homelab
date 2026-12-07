//! Standard `boot` module for `forge-repo-tools`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, process, QA driver, and `RepoToolsService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

mod config;
mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

#[cfg(test)]
mod tests;

pub use config::{BootError, Config};
pub use registration::{
    register, register_with, register_with_facade, FacadeFactories, Factories, FsFactory,
    GenericFactories, InjectedFactory, ProcessFactory, QaDriverFactory, ServiceFactory, FS_BINDING,
    GROUP_ID, PROCESS_BINDING, QA_DRIVER_BINDING, SERVICE_BINDING,
};
