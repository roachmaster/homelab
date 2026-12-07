//! In-memory process, stage, and filesystem doubles for `forge_ci::verifier::boot`.

use super::{
    BootError, StageEmitRequest, StageEmitResponse, VerifierFsRequest, VerifierFsResponse,
    FS_BINDING, HOST_BINDING, PROCESS_BINDING, STAGE_BINDING,
};
use crate::verifier::{ExecutionRequest, ExecutionResult};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.ci_verifier.memory";

/// In-memory `ExecutionRequest` `IoClient` double.
#[derive(Clone, Debug)]
pub struct MemoryProcess {
    code: i32,
    stdout: Vec<u8>,
    recorded: Arc<Mutex<Vec<Vec<String>>>>,
}

impl MemoryProcess {
    pub fn ok(code: i32, stdout: &[u8]) -> Self {
        Self {
            code,
            stdout: stdout.to_vec(),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn call_count(&self) -> usize {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }
}

impl Default for MemoryProcess {
    fn default() -> Self {
        Self::ok(0, b"")
    }
}

impl IoClient for MemoryProcess {
    type Request = ExecutionRequest;
    type Response = ExecutionResult;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request.argv);
        Ok(ExecutionResult {
            code: self.code,
            stdout: self.stdout.clone(),
            interrupted: false,
        })
    }
}

/// In-memory stage emitter `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryStageEmitter {
    events: Arc<Mutex<Vec<StageEmitRequest>>>,
}

impl MemoryStageEmitter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn events(&self) -> Vec<StageEmitRequest> {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl IoClient for MemoryStageEmitter {
    type Request = StageEmitRequest;
    type Response = StageEmitResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request);
        Ok(StageEmitResponse { accepted: true })
    }
}

/// In-memory verifier filesystem `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryVerifierFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemoryVerifierFs {
    pub fn new() -> Self {
        Self::default()
    }
}

impl IoClient for MemoryVerifierFs {
    type Request = VerifierFsRequest;
    type Response = VerifierFsResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            VerifierFsRequest::ReadBytes(path) => files
                .get(&path)
                .cloned()
                .map(VerifierFsResponse::Bytes)
                .ok_or_else(|| BootError::Construction(format!("missing {}", path.display()))),
            VerifierFsRequest::WriteBytes { path, bytes } => {
                files.insert(path, bytes);
                Ok(VerifierFsResponse::Written)
            }
            VerifierFsRequest::Exists(path) => {
                Ok(VerifierFsResponse::Exists(files.contains_key(&path)))
            }
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub process: MemoryProcess,
    pub stage: MemoryStageEmitter,
    pub fs: MemoryVerifierFs,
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
    pub process: MemoryFactory<MemoryProcess>,
    pub stage: MemoryFactory<MemoryStageEmitter>,
    pub fs: MemoryFactory<MemoryVerifierFs>,
}

/// Stage in-memory doubles for `forge_ci::verifier` (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[PROCESS_BINDING, STAGE_BINDING, FS_BINDING, HOST_BINDING],
        &[],
        MemoryFactories {
            process: MemoryFactory(seed.process),
            stage: MemoryFactory(seed.stage),
            fs: MemoryFactory(seed.fs),
        },
    )
    .map_err(BootError::Registration)
}
