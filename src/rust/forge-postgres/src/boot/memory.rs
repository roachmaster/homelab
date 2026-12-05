//! In-memory test doubles for `forge-postgres::boot`.

#[cfg(any(test, feature = "test-doubles"))]
#[path = "memory_session.rs"]
pub mod memory_session;

#[cfg(any(test, feature = "test-doubles"))]
pub use memory_session::{
    decode_param, test_pg_config, FixtureRow, MemorySessionClient, RecordedStatement,
    ScriptedError, ScriptedReply, ScriptedSessionProvider,
};

use crate::boot::{
    BootError, ProofFsRequest, ProofFsResponse, CI_EVENT_STORE_BINDING, FS_BINDING, PROXY_BINDING,
    PUBLICATION_STORE_BINDING, RECONCILER_SESSION_BINDING, USAGE_STORE_BINDING,
    WORKER_SESSION_BINDING, WORKER_STORE_BINDING, WORK_EXTERNAL_BINDING, WORK_STORE_BINDING,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.postgres.memory";

/// In-memory `ProofFsRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryProofFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemoryProofFs {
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

impl IoClient for MemoryProofFs {
    type Request = ProofFsRequest;
    type Response = ProofFsResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            ProofFsRequest::ReadBytes(path) => files
                .get(&path)
                .cloned()
                .map(ProofFsResponse::Bytes)
                .ok_or_else(|| BootError::Construction(format!("missing {}", path.display()))),
            ProofFsRequest::WriteBytes { path, bytes } => {
                files.insert(path, bytes);
                Ok(ProofFsResponse::Written)
            }
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub fs: MemoryProofFs,
    pub sessions: ScriptedSessionProvider,
}

#[derive(Clone, Debug)]
pub struct MemoryFsFactory {
    fs: MemoryProofFs,
    sessions: ScriptedSessionProvider,
}

impl MemoryFsFactory {
    pub fn sessions(&self) -> &ScriptedSessionProvider {
        &self.sessions
    }
}

impl Factory<MemoryProofFs> for MemoryFsFactory {
    type Error = BootError;

    fn create(&self) -> Result<MemoryProofFs, Self::Error> {
        Ok(self.fs.clone())
    }
}

/// Stage in-memory doubles providing all `forge-postgres` bindings (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFsFactory>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[
            WORKER_SESSION_BINDING,
            RECONCILER_SESSION_BINDING,
            PROXY_BINDING,
            FS_BINDING,
            WORK_STORE_BINDING,
            WORK_EXTERNAL_BINDING,
            WORKER_STORE_BINDING,
            PUBLICATION_STORE_BINDING,
            CI_EVENT_STORE_BINDING,
            USAGE_STORE_BINDING,
        ],
        &[],
        MemoryFsFactory {
            fs: seed.fs,
            sessions: seed.sessions,
        },
    )
    .map_err(BootError::Registration)
}
