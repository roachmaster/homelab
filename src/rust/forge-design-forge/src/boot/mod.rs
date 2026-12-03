//! Standard `boot` module for `forge-design-forge`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, LLM, and `DesignForgeService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

use crate::assembly::{DesignForgeConfig, DesignForgeServiceFactory};
use crate::policy::DesignForgeService;
#[cfg(feature = "http")]
use crate::ports::UreqLlmClient;
use crate::ports::{
    FsError, FsRequest, FsResponse, LlmError, LlmRequest, LlmResponse, SystemFsClient,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;

pub const GROUP_ID: &str = "forge.design_forge";
pub const FS_BINDING: &str = "forge.design_forge.fs";
pub const LLM_BINDING: &str = "forge.design_forge.llm";
pub const SERVICE_BINDING: &str = "forge.design_forge.service";

/// Pure startup configuration for `forge-design-forge`.
pub type Config = DesignForgeConfig;

/// Typed startup failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "design-forge configuration error: {msg}"),
            Self::Registration(err) => write!(f, "design-forge registration error: {err}"),
            Self::Construction(msg) => write!(f, "design-forge construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}

/// Repeatable `Factory` for `SystemFsClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct FsFactory;

impl Factory<SystemFsClient> for FsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemFsClient, Self::Error> {
        Ok(SystemFsClient)
    }
}

/// Repeatable `Factory` for `UreqLlmClient` (requires `http` feature).
#[cfg(feature = "http")]
#[derive(Clone, Copy, Debug, Default)]
pub struct LlmFactory;

#[cfg(feature = "http")]
impl Factory<UreqLlmClient> for LlmFactory {
    type Error = BootError;

    fn create(&self) -> Result<UreqLlmClient, Self::Error> {
        Ok(UreqLlmClient)
    }
}

/// Repeatable `Factory` for `DesignForgeService<F, L>` returning `BootError`.
#[derive(Clone, Debug)]
pub struct ServiceFactory<F, L> {
    inner: DesignForgeServiceFactory<F, L>,
}

impl<F, L> ServiceFactory<F, L>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    pub fn new(config: Config, fs: F, llm: L) -> Self {
        Self {
            inner: DesignForgeServiceFactory::new(config, fs, llm),
        }
    }
}

impl<F, L> Factory<DesignForgeService<F, L>> for ServiceFactory<F, L>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<DesignForgeService<F, L>, Self::Error> {
        self.inner
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))
    }
}

/// Generic repeatable `Factory` for caller-injected `IoClient` doubles.
#[derive(Clone, Debug)]
pub struct InjectedFactory<T> {
    value: T,
}

impl<T: Clone> Factory<T> for InjectedFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.value.clone())
    }
}

/// Cohesive production factory bundle returned by `boot::register` (`http` feature).
#[cfg(feature = "http")]
#[derive(Clone, Debug)]
pub struct Factories {
    pub fs: FsFactory,
    pub llm: LlmFactory,
    pub service: ServiceFactory<SystemFsClient, UreqLlmClient>,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<F, L> {
    pub fs: InjectedFactory<F>,
    pub llm: InjectedFactory<L>,
    pub service: ServiceFactory<F, L>,
}

/// Effect-free production registrar for `forge-design-forge` (`http` feature).
#[cfg(feature = "http")]
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    PreparedGroup::new(
        GROUP_ID,
        &[FS_BINDING, LLM_BINDING, SERVICE_BINDING],
        &[],
        Factories {
            fs: FsFactory,
            llm: LlmFactory,
            service: ServiceFactory::new(config, SystemFsClient, UreqLlmClient),
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected FS and LLM `IoClient` doubles.
pub fn register_with<F, L>(
    config: Config,
    fs: F,
    llm: L,
) -> Result<PreparedGroup<GenericFactories<F, L>>, BootError>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    PreparedGroup::new(
        GROUP_ID,
        &[FS_BINDING, LLM_BINDING, SERVICE_BINDING],
        &[],
        GenericFactories {
            fs: InjectedFactory { value: fs.clone() },
            llm: InjectedFactory { value: llm.clone() },
            service: ServiceFactory::new(config, fs, llm),
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

#[cfg(test)]
mod tests;
