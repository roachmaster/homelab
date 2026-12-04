//! Standard `boot` module for `forge-asset-cook`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, rasterizer process, and `AssetCookService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register, register_with, register_with_facade, BootError, Config, FacadeFactories, Factories,
    FsFactory, GenericFactories, InjectedFactory, ProcessFactory, ServiceFactory, FS_BINDING,
    GROUP_ID, PROCESS_BINDING, SERVICE_BINDING,
};
