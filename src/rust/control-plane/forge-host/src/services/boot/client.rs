//! Service-manager `IoClient` port over `ServiceManager`.

use super::config::BootError;
use crate::services::manager::{load_inventory, ServiceManager};
use forge_core::io_client::IoClient;
use serde_yaml_ng::Value as Yaml;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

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
