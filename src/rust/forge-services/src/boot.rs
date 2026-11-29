//! Standard `boot` module for `forge-services`.
//!
//! Exports `GROUP_ID` and `MANAGER_BINDING`, pure `Config`, typed `BootError`,
//! `ServiceRequest` / `ServiceResponse` `IoClient` port over `ServiceManager`,
//! repeatable `ManagerFactory`, effect-free `register` / `register_with`, and
//! `boot::memory` in-memory doubles.

use crate::manager::{load_inventory, subprocess_run, ServiceManager};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_yaml_ng::Value as Yaml;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::time::Instant;

pub const GROUP_ID: &str = "forge.services";
pub const MANAGER_BINDING: &str = "forge.services.manager";

/// Prepared request over the systemd service-manager `IoClient` port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceRequest {
    Status { unit: String },
    RunCommand { argv: Vec<String> },
    LoadInventory { path: PathBuf },
}

/// Typed outcome from a `ServiceRequest`.
#[derive(Clone, Debug)]
pub enum ServiceResponse {
    Properties(BTreeMap<String, String>),
    Output(String),
    Inventory(BTreeMap<String, Yaml>),
}

/// Production service-manager `IoClient` backed by `ServiceManager`.
#[derive(Clone)]
pub struct SystemManagerClient {
    manager: Arc<ServiceManager>,
}

impl fmt::Debug for SystemManagerClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemManagerClient")
            .field("unit_root", &self.manager.unit_root)
            .finish()
    }
}

impl SystemManagerClient {
    pub fn new(manager: ServiceManager) -> Self {
        Self {
            manager: Arc::new(manager),
        }
    }

    pub fn manager(&self) -> &ServiceManager {
        &self.manager
    }
}

impl IoClient for SystemManagerClient {
    type Request = ServiceRequest;
    type Response = ServiceResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            ServiceRequest::Status { unit } => self
                .manager
                .status(&unit)
                .map(ServiceResponse::Properties)
                .map_err(|err| BootError::Construction(err.to_string())),
            ServiceRequest::RunCommand { argv } => {
                if argv.is_empty() {
                    return Err(BootError::Configuration("argv must not be empty".into()));
                }
                (self.manager.run)(&argv)
                    .map(ServiceResponse::Output)
                    .map_err(|err| BootError::Construction(err.to_string()))
            }
            ServiceRequest::LoadInventory { path } => load_inventory(&path)
                .map(ServiceResponse::Inventory)
                .map_err(|err| BootError::Construction(err.to_string())),
        }
    }
}

/// Pure startup configuration for `forge-services`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub unit_root: PathBuf,
    pub inventory_path: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            unit_root: PathBuf::from("/etc/systemd/system"),
            inventory_path: PathBuf::from("/etc/homelab-forge/services.yaml"),
        }
    }
}

impl Config {
    pub fn new(unit_root: impl Into<PathBuf>, inventory_path: impl Into<PathBuf>) -> Self {
        Self {
            unit_root: unit_root.into(),
            inventory_path: inventory_path.into(),
        }
    }

    /// Pure configuration validation without filesystem or subprocess I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        for (label, path) in [
            ("unit_root", &self.unit_root),
            ("inventory_path", &self.inventory_path),
        ] {
            if !path.is_absolute()
                || path.as_os_str().is_empty()
                || path.components().any(|c| c == Component::ParentDir)
            {
                return Err(BootError::Configuration(format!(
                    "{label} must be an absolute path without parent segments"
                )));
            }
        }
        Ok(())
    }
}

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
            Self::Configuration(msg) => write!(f, "services configuration error: {msg}"),
            Self::Registration(err) => write!(f, "services registration error: {err}"),
            Self::Construction(msg) => write!(f, "services construction error: {msg}"),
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

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    //! In-memory doubles for `forge-services::boot`.

    use super::{BootError, ServiceRequest, ServiceResponse, MANAGER_BINDING};
    use forge_core::bootstrap::PreparedGroup;
    use forge_core::io_client::IoClient;
    use forge_core::provider::Factory;
    use serde_yaml_ng::Value as Yaml;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    pub const MEMORY_GROUP_ID: &str = "forge.services.memory";

    #[derive(Default, Debug)]
    struct MemoryServiceState {
        statuses: BTreeMap<String, BTreeMap<String, String>>,
        inventories: BTreeMap<PathBuf, BTreeMap<String, Yaml>>,
        commands: Vec<Vec<String>>,
    }

    /// In-memory `ServiceRequest` `IoClient` double.
    #[derive(Clone, Default, Debug)]
    pub struct MemoryServiceClient {
        state: Arc<Mutex<MemoryServiceState>>,
    }

    impl MemoryServiceClient {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn seed_status(&self, unit: impl Into<String>, props: BTreeMap<String, String>) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .statuses
                .insert(unit.into(), props);
        }

        pub fn seed_inventory(&self, path: impl Into<PathBuf>, components: BTreeMap<String, Yaml>) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .inventories
                .insert(path.into(), components);
        }

        pub fn recorded_commands(&self) -> Vec<Vec<String>> {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .commands
                .clone()
        }
    }

    impl IoClient for MemoryServiceClient {
        type Request = ServiceRequest;
        type Response = ServiceResponse;
        type Error = BootError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                ServiceRequest::Status { unit } => Ok(ServiceResponse::Properties(
                    state.statuses.get(&unit).cloned().unwrap_or_default(),
                )),
                ServiceRequest::RunCommand { argv } => {
                    state.commands.push(argv);
                    Ok(ServiceResponse::Output("ok\n".into()))
                }
                ServiceRequest::LoadInventory { path } => state
                    .inventories
                    .get(&path)
                    .cloned()
                    .map(ServiceResponse::Inventory)
                    .ok_or_else(|| {
                        BootError::Construction(format!("missing inventory {}", path.display()))
                    }),
            }
        }
    }

    #[derive(Clone, Default, Debug)]
    pub struct MemorySeed {
        pub manager: MemoryServiceClient,
    }

    #[derive(Clone, Debug)]
    pub struct MemoryManagerFactory {
        manager: MemoryServiceClient,
    }

    impl Factory<MemoryServiceClient> for MemoryManagerFactory {
        type Error = BootError;

        fn create(&self) -> Result<MemoryServiceClient, Self::Error> {
            Ok(self.manager.clone())
        }
    }

    /// Stage in-memory doubles for `forge-services` (`requires: &[]`).
    pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryManagerFactory>, BootError> {
        PreparedGroup::new(
            MEMORY_GROUP_ID,
            &[MANAGER_BINDING],
            &[],
            MemoryManagerFactory {
                manager: seed.manager,
            },
        )
        .map_err(BootError::Registration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemorySeed, MemoryServiceClient};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton};

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config::new("relative/systemd", "/etc/services.yaml");
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = Config::new("/nonexistent/forge-services-units", "/etc/services.yaml");
        let group = register(cfg).expect("register succeeds without touching disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(
            f.manager.create(),
            Err(BootError::Construction(_))
        ));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap();
        let dup = reg
            .register(register(Config::default()).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.services.conflict", &[MANAGER_BINDING], &[], ()).unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: MANAGER_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        assert_eq!(frozen.group_count(), 1);
    }

    // Conformance Test 3: downstream consumer requiring MANAGER_BINDING fails when missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.services.test_consumer",
                &["forge.services.test_consumer.out"],
                &[MANAGER_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing manager binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { .. }
        ));

        let misordered = Registry::new()
            .register(consumer())
            .unwrap()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered services group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory double
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let client = MemoryServiceClient::new();
        client.seed_status(
            "forge-web.service",
            BTreeMap::from([("ActiveState".into(), "active".into())]),
        );

        let frozen = Registry::new()
            .register(register_with(Config::default(), client).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();
        let prov = Singleton::new(f.manager.create().unwrap());
        let resp = prov
            .acquire()
            .unwrap()
            .execute(ServiceRequest::Status {
                unit: "forge-web.service".into(),
            })
            .unwrap();
        assert!(matches!(
            resp,
            ServiceResponse::Properties(p) if p.get("ActiveState").map(String::as_str) == Some("active")
        ));

        let mem_frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem_frozen.group_count(), 1);
    }
}
