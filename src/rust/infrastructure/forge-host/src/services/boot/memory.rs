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
