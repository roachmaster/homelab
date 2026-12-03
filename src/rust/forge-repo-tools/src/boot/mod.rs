//! Standard `boot` module for `forge-repo-tools`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, process, QA driver, and `RepoToolsService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

use crate::assembly::{RepoToolsConfig, RepoToolsFactory, RepoToolsService};
use crate::error::RepoToolError;
use crate::ports::{
    QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
    RepoProcResponse, SystemRepoFs,
};
use crate::process::{FacadeRepoProcess, SystemRepoProcess};
use crate::qa_driver::{FacadeQaDriver, SystemQaDriver};
use forge_clients::boot::{FacadeProvider, FACADE_BINDING};
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

pub const GROUP_ID: &str = "forge.repo_tools";
pub const FS_BINDING: &str = "forge.repo_tools.fs";
pub const PROCESS_BINDING: &str = "forge.repo_tools.process";
pub const QA_DRIVER_BINDING: &str = "forge.repo_tools.qa_driver";
pub const SERVICE_BINDING: &str = "forge.repo_tools.service";

/// Pure startup configuration for `forge-repo-tools`.
pub type Config = RepoToolsConfig;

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
            Self::Configuration(msg) => write!(f, "repo-tools configuration error: {msg}"),
            Self::Registration(err) => write!(f, "repo-tools registration error: {err}"),
            Self::Construction(msg) => write!(f, "repo-tools construction error: {msg}"),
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

/// Repeatable `Factory` for `SystemRepoFs`.
///
/// Validates `repo_root` exists as a directory only at `create()`, never at `register()`.
#[derive(Clone, Debug)]
pub struct FsFactory {
    repo_root: PathBuf,
}

impl Factory<SystemRepoFs> for FsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemRepoFs, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.repo_root).map_err(|err| {
            BootError::Construction(format!(
                "repo_root {} unavailable: {err}",
                self.repo_root.display()
            ))
        })?;
        if !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "repo_root {} must be a directory",
                self.repo_root.display()
            )));
        }
        Ok(SystemRepoFs)
    }
}

/// Repeatable `Factory` for `SystemRepoProcess`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessFactory;

impl Factory<SystemRepoProcess> for ProcessFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemRepoProcess, Self::Error> {
        Ok(SystemRepoProcess)
    }
}

/// Repeatable `Factory` for `SystemQaDriver`.
#[derive(Clone, Copy, Debug, Default)]
pub struct QaDriverFactory;

impl Factory<SystemQaDriver> for QaDriverFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemQaDriver, Self::Error> {
        Ok(SystemQaDriver)
    }
}

/// Repeatable `Factory` for `RepoToolsService<F, P>` returning `BootError`.
#[derive(Clone, Debug)]
pub struct ServiceFactory<F, P> {
    inner: RepoToolsFactory<F, P>,
}

impl<F, P> ServiceFactory<F, P>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
{
    pub fn new(config: Config, fs: F, proc: P) -> Self {
        Self {
            inner: RepoToolsFactory::new(config, fs, proc),
        }
    }
}

impl<F, P> Factory<RepoToolsService<F, P>> for ServiceFactory<F, P>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<RepoToolsService<F, P>, Self::Error> {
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

/// Cohesive production factory bundle returned by `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub fs: FsFactory,
    pub process: ProcessFactory,
    pub qa_driver: QaDriverFactory,
    pub service: ServiceFactory<SystemRepoFs, SystemRepoProcess>,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<F, P, Q> {
    pub fs: InjectedFactory<F>,
    pub process: InjectedFactory<P>,
    pub qa_driver: InjectedFactory<Q>,
    pub service: ServiceFactory<F, P>,
}

/// Effect-free production registrar for `forge-repo-tools`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    let repo_root = config.repo_root.clone();
    PreparedGroup::new(
        GROUP_ID,
        &[
            FS_BINDING,
            PROCESS_BINDING,
            QA_DRIVER_BINDING,
            SERVICE_BINDING,
        ],
        &[],
        Factories {
            fs: FsFactory { repo_root },
            process: ProcessFactory,
            qa_driver: QaDriverFactory,
            service: ServiceFactory::new(config, SystemRepoFs, SystemRepoProcess),
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected FS, process, and QA driver doubles.
pub fn register_with<F, P, Q>(
    config: Config,
    fs: F,
    proc: P,
    qa_driver: Q,
) -> Result<PreparedGroup<GenericFactories<F, P, Q>>, BootError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
    Q: IoClient<Request = QaDriverRequest, Response = QaDriverOutcome, Error = RepoToolError>
        + Clone,
{
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            FS_BINDING,
            PROCESS_BINDING,
            QA_DRIVER_BINDING,
            SERVICE_BINDING,
        ],
        &[],
        GenericFactories {
            fs: InjectedFactory { value: fs.clone() },
            process: InjectedFactory {
                value: proc.clone(),
            },
            qa_driver: InjectedFactory { value: qa_driver },
            service: ServiceFactory::new(config, fs, proc),
        },
    )
    .map_err(BootError::Registration)
}

/// Facade-bound factory bundle returned by [`register_with_facade`].
#[derive(Clone, Debug)]
pub struct FacadeFactories {
    pub config: Config,
    pub fs: FsFactory,
}

impl FacadeFactories {
    pub fn bind_service(
        &self,
        facade: FacadeProvider,
    ) -> Result<RepoToolsService<SystemRepoFs, FacadeRepoProcess>, BootError> {
        let fs = self.fs.create()?;
        Ok(RepoToolsService::new(
            self.config.repo_root.clone(),
            self.config.rust_root.clone(),
            fs,
            FacadeRepoProcess::new(facade),
        ))
    }

    pub fn bind_service_with<F>(
        &self,
        fs: F,
        facade: FacadeProvider,
    ) -> RepoToolsService<F, FacadeRepoProcess>
    where
        F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    {
        RepoToolsService::new(
            self.config.repo_root.clone(),
            self.config.rust_root.clone(),
            fs,
            FacadeRepoProcess::new(facade),
        )
    }

    pub fn bind_qa_driver(&self, facade: FacadeProvider) -> FacadeQaDriver {
        FacadeQaDriver::new(facade)
    }
}

/// Effect-free facade registrar requiring `forge.clients.facade` and `forge.clients.process`
/// at `Registry::freeze()`.
pub fn register_with_facade(config: Config) -> Result<PreparedGroup<FacadeFactories>, BootError> {
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    let repo_root = config.repo_root.clone();
    PreparedGroup::new(
        GROUP_ID,
        &[
            FS_BINDING,
            PROCESS_BINDING,
            QA_DRIVER_BINDING,
            SERVICE_BINDING,
        ],
        &[FACADE_BINDING, CLIENT_PROCESS_BINDING],
        FacadeFactories {
            config,
            fs: FsFactory { repo_root },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

#[cfg(test)]
mod tests;
