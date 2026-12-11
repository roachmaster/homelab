//! In-memory boot clients and registrar for `forge-portal-release-actor`.

use super::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.portal_release_actor.memory";

#[derive(Default, Debug)]
struct SystemState {
    properties: BTreeMap<String, String>,
    reloaded: usize,
    restarted: usize,
    restart_pending: bool,
}

/// In-memory `SystemRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct FakeSystem {
    state: Arc<Mutex<SystemState>>,
}

impl FakeSystem {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_property(&self, key: impl Into<String>, value: impl Into<String>) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .properties
            .insert(key.into(), value.into());
    }

    pub fn reload_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .reloaded
    }
}

impl IoClient for FakeSystem {
    type Request = SystemRequest;
    type Response = SystemResponse;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            SystemRequest::Show(key) => Ok(SystemResponse::Property(
                state.properties.get(&key).cloned().unwrap_or_default(),
            )),
            SystemRequest::Current => Ok(SystemResponse::Current(Map::new())),
            SystemRequest::Reload => {
                state.reloaded += 1;
                Ok(SystemResponse::Unit)
            }
            SystemRequest::Restart => {
                state.restarted += 1;
                Ok(SystemResponse::Unit)
            }
            SystemRequest::RestartPending => Ok(SystemResponse::Flag(state.restart_pending)),
            SystemRequest::EnsureEntryBridge | SystemRequest::CandidateStop(_) => {
                Ok(SystemResponse::Unit)
            }
        }
    }
}

/// In-memory `ProbeRequest` `IoClient` double.
#[derive(Clone, Copy, Debug)]
pub struct MemoryProbe {
    pub healthy: bool,
    pub status: u16,
}

impl Default for MemoryProbe {
    fn default() -> Self {
        Self {
            healthy: true,
            status: 200,
        }
    }
}

impl IoClient for MemoryProbe {
    type Request = ProbeRequest;
    type Response = ProbeResponse;
    type Error = BootError;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(ProbeResponse {
            healthy: self.healthy,
            status: self.status,
        })
    }
}

/// Stage an in-memory upstream facade and process binding to satisfy `register_with_facade(config)` in tests.
pub fn register_upstream() -> Result<PreparedGroup<()>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[FACADE_BINDING, CLIENT_PROCESS_BINDING],
        &[],
        (),
    )
    .map_err(BootError::Registration)
}
