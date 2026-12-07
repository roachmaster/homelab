//! Service manager factory registration.

use super::config::{BootError, Config};
use crate::manager::{subprocess_run, subprocess_run_with_facade, ServiceManager};
use forge_clients::boot::{FacadeProvider, FACADE_BINDING};
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

pub use super::client::{ServiceRequest, ServiceResponse, SystemManagerClient};

pub const GROUP_ID: &str = "forge.services";
pub const MANAGER_BINDING: &str = "forge.services.manager";

/// Repeatable `Factory` for `SystemManagerClient`.
///
/// Validates `unit_root` exists as a non-symlink directory only at `create()`.
#[derive(Clone, Debug)]
pub struct ManagerFactory {
    unit_root: PathBuf,
}

impl Factory<SystemManagerClient> for ManagerFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemManagerClient, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.unit_root).map_err(|err| {
            BootError::Construction(format!(
                "unit_root {} unavailable: {err}",
                self.unit_root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "unit_root {} must be a real directory",
                self.unit_root.display()
            )));
        }
        Ok(SystemManagerClient::new(ServiceManager {
            unit_root: self.unit_root.clone(),
            run: Arc::new(subprocess_run),
            sleep: Arc::new(std::thread::sleep),
            now: Arc::new(Instant::now),
        }))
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

/// Cohesive factory bundle returned by `Frozen::into_factories()` for `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub manager: ManagerFactory,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<M> {
    pub manager: InjectedFactory<M>,
}

/// Effect-free production registrar for `forge-services`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[MANAGER_BINDING],
        &[],
        Factories {
            manager: ManagerFactory {
                unit_root: config.unit_root,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting an injected service-manager `IoClient` double.
pub fn register_with<M>(
    config: Config,
    manager: M,
) -> Result<PreparedGroup<GenericFactories<M>>, BootError>
where
    M: IoClient<Request = ServiceRequest, Response = ServiceResponse, Error = BootError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[MANAGER_BINDING],
        &[],
        GenericFactories {
            manager: InjectedFactory { value: manager },
        },
    )
    .map_err(BootError::Registration)
}

/// Facade-bound factory bundle returned by [`register_with_facade`].
#[derive(Clone, Debug)]
pub struct FacadeFactories {
    pub unit_root: PathBuf,
}

impl FacadeFactories {
    pub fn bind_manager(&self, facade: FacadeProvider) -> Result<SystemManagerClient, BootError> {
        let meta = std::fs::symlink_metadata(&self.unit_root).map_err(|err| {
            BootError::Construction(format!(
                "unit_root {} unavailable: {err}",
                self.unit_root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "unit_root {} must be a real directory",
                self.unit_root.display()
            )));
        }
        Ok(SystemManagerClient::new(ServiceManager {
            unit_root: self.unit_root.clone(),
            run: Arc::new(move |argv| subprocess_run_with_facade(&facade, argv)),
            sleep: Arc::new(std::thread::sleep),
            now: Arc::new(Instant::now),
        }))
    }
}

/// Effect-free facade registrar requiring `forge.clients.facade` and `forge.clients.process`
/// at `Registry::freeze()`.
pub fn register_with_facade(config: Config) -> Result<PreparedGroup<FacadeFactories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[MANAGER_BINDING],
        &[FACADE_BINDING, CLIENT_PROCESS_BINDING],
        FacadeFactories {
            unit_root: config.unit_root,
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
#[path = "memory.rs"]
pub mod memory;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
