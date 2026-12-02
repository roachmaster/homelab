//! In-memory test doubles for `forge-usage::boot`.

use crate::boot::{
    BootError, UsageFsRequest, UsageFsResponse, UsageRpcRequest, UsageRpcResponse,
    UsageStoreRequest, UsageStoreResponse, STORE_BINDING,
};
use crate::rpc::ProviderFailure;
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.usage.memory";

/// In-memory usage filesystem `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryUsageFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemoryUsageFs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path.into(), bytes.into());
    }
}

impl IoClient for MemoryUsageFs {
    type Request = UsageFsRequest;
    type Response = UsageFsResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            UsageFsRequest::ReadBytes(path) => files
                .get(&path)
                .cloned()
                .map(UsageFsResponse::Bytes)
                .ok_or_else(|| BootError::Construction(format!("missing {}", path.display()))),
            UsageFsRequest::Exists(path) => Ok(UsageFsResponse::Exists(files.contains_key(&path))),
        }
    }
}

/// In-memory usage store `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct FakeUsageStore {
    snapshots: Arc<Mutex<BTreeMap<String, Value>>>,
}

impl FakeUsageStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl IoClient for FakeUsageStore {
    type Request = UsageStoreRequest;
    type Response = UsageStoreResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut snapshots = self.snapshots.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            UsageStoreRequest::Ping => Ok(UsageStoreResponse::Ready),
            UsageStoreRequest::RecordSnapshot { provider, payload } => {
                snapshots.insert(provider, payload);
                Ok(UsageStoreResponse::Recorded)
            }
            UsageStoreRequest::LatestSnapshot { provider } => Ok(UsageStoreResponse::Snapshot(
                snapshots.get(&provider).cloned(),
            )),
        }
    }
}

/// In-memory metadata RPC `IoClient` double.
#[derive(Clone, Debug)]
pub struct FakeUsageRpc {
    payload: Value,
}

impl FakeUsageRpc {
    pub fn returning(payload: Value) -> Self {
        Self { payload }
    }
}

impl Default for FakeUsageRpc {
    fn default() -> Self {
        Self::returning(json!({"ok": true}))
    }
}

impl IoClient for FakeUsageRpc {
    type Request = UsageRpcRequest;
    type Response = UsageRpcResponse;
    type Error = ProviderFailure;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(UsageRpcResponse {
            payload: self.payload.clone(),
        })
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub store: FakeUsageStore,
    pub rpc: FakeUsageRpc,
    pub fs: MemoryUsageFs,
}

#[derive(Clone, Debug)]
pub struct MemoryFactory<T>(T);

impl<T: Clone> Factory<T> for MemoryFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Debug)]
pub struct MemoryFactories {
    pub store: MemoryFactory<FakeUsageStore>,
    pub rpc: MemoryFactory<FakeUsageRpc>,
    pub fs: MemoryFactory<MemoryUsageFs>,
}

/// Stage the in-memory `forge.usage.store` replacement (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[STORE_BINDING],
        &[],
        MemoryFactories {
            store: MemoryFactory(seed.store),
            rpc: MemoryFactory(seed.rpc),
            fs: MemoryFactory(seed.fs),
        },
    )
    .map_err(BootError::Registration)
}
