//! Standard `boot` module for `forge-design-forge`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, LLM, and `DesignForgeService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

mod registration;

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

#[cfg(feature = "http")]
pub use registration::{register, Factories, LlmFactory};

pub use registration::{
    register_with, BootError, Config, FsFactory, GenericFactories, InjectedFactory, ServiceFactory,
    FS_BINDING, GROUP_ID, LLM_BINDING, SERVICE_BINDING,
};
