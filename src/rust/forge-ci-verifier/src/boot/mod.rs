//! Standard `boot` module for `forge-ci-verifier`.
//!
//! Owns the legacy host `assembly` registrar, `GROUP_ID` and `*_BINDING`
//! constants, pure `Config`, typed `BootError`, `IoClient` ports for process
//! execution (`NativeProcess`), stage emission, and verifier filesystem
//! operations, effect-free `register` and `register_with`, and `boot::memory`
//! doubles.

pub mod assembly;
mod config;
mod registration;

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use config::{BootError, Config};
pub use registration::{
    register, register_with, Factories, FsFactory, GenericFactories, HostFactory, HostRecipe,
    InjectedFactory, ProcessFactory, StageEmitRequest, StageEmitResponse, StageFactory,
    SystemStageEmitter, SystemVerifierFs, VerifierFsRequest, VerifierFsResponse, FS_BINDING,
    GROUP_ID, HOST_BINDING, PROCESS_BINDING, STAGE_BINDING,
};
