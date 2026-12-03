//! In-memory test doubles for `forge-ide-web-host::boot`.

use crate::boot::{
    AssetReadRequest, AssetReadResponse, BootError, InspectionRequest, InspectionResponse,
    RelayKind, RelayRequest, RelayResponse, REMOTE_HTTPS_BINDING, WEB_ASSETS_BINDING,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_remote::RemoteError;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.ide_web_host.memory";

/// In-memory static asset `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryAssetsClient {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl MemoryAssetsClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed(&self, path: impl Into<String>, bytes: impl Into<Vec<u8>>) {
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path.into(), bytes.into());
    }
}

impl IoClient for MemoryAssetsClient {
    type Request = AssetReadRequest;
    type Response = AssetReadResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&request.path)
            .cloned()
            .map(|bytes| AssetReadResponse { bytes })
            .ok_or_else(|| BootError::Construction(format!("missing asset {}", request.path)))
    }
}

type RelayRoutes = Arc<Mutex<BTreeMap<(RelayKind, String), (u16, Vec<u8>)>>>;

/// In-memory backend relay `IoClient` double covering chat, studio, usage, and work.
#[derive(Clone, Default, Debug)]
pub struct MemoryRelayClient {
    routes: RelayRoutes,
}

impl MemoryRelayClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed(&self, kind: RelayKind, path: impl Into<String>, status: u16, body: &[u8]) {
        self.routes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert((kind, path.into()), (status, body.to_vec()));
    }
}

impl IoClient for MemoryRelayClient {
    type Request = RelayRequest;
    type Response = RelayResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.routes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&(request.kind, request.path.clone()))
            .cloned()
            .map(|(status, body)| RelayResponse { status, body })
            .ok_or_else(|| BootError::Construction(format!("unseeded relay {:?}", request.path)))
    }
}

/// In-memory `InspectionRequest` `IoClient` double.
#[derive(Clone, Debug)]
pub struct MemoryInspectionClient {
    error: RemoteError,
}

impl Default for MemoryInspectionClient {
    fn default() -> Self {
        Self::forbidden()
    }
}

impl MemoryInspectionClient {
    pub fn forbidden() -> Self {
        Self {
            error: RemoteError::Forbidden,
        }
    }
}

impl IoClient for MemoryInspectionClient {
    type Request = InspectionRequest;
    type Response = InspectionResponse;
    type Error = RemoteError;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Err(self.error)
    }
}

/// Seed data for upstream `forge.remote_https.client` and `forge.ide_web.assets` doubles.
#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub assets: MemoryAssetsClient,
    pub relays: MemoryRelayClient,
    pub inspection: MemoryInspectionClient,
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
    pub assets: MemoryFactory<MemoryAssetsClient>,
    pub relays: MemoryFactory<MemoryRelayClient>,
    pub inspection: MemoryFactory<MemoryInspectionClient>,
}

/// Stage in-memory upstream doubles satisfying `REMOTE_HTTPS_BINDING` and `WEB_ASSETS_BINDING`.
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[REMOTE_HTTPS_BINDING, WEB_ASSETS_BINDING],
        &[],
        MemoryFactories {
            assets: MemoryFactory(seed.assets),
            relays: MemoryFactory(seed.relays),
            inspection: MemoryFactory(seed.inspection),
        },
    )
    .map_err(BootError::Registration)
}
