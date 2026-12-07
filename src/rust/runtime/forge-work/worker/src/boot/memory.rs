//! In-memory test doubles for `forge_work::worker::boot`.

use crate::worker::boot::{
    BootError, WorkerStoreRequest, WorkerStoreResponse, WorkspaceFsRequest, WorkspaceFsResponse,
    STORE_BINDING, USAGE_COLLECTOR_BINDING,
};
use crate::worker::error::WorkerError;
use crate::worker::ports_runtime::GitRunner;
use crate::worker::process_exec::{ProcessOutput, ProcessRequest};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub use crate::worker::ports_worker::NullCooldown;

pub const MEMORY_GROUP_ID: &str = "forge.work_worker.memory";

/// In-memory `ProcessRequest` `IoClient` double.
#[derive(Clone, Debug)]
pub struct FakeProcessExec {
    output: Result<ProcessOutput, WorkerError>,
    recorded: Arc<Mutex<Vec<ProcessRequest>>>,
}

impl FakeProcessExec {
    pub fn ok(exit_code: i32, stdout: &[u8], stderr: &[u8]) -> Self {
        Self {
            output: Ok(ProcessOutput {
                exit_code,
                stdout: stdout.to_vec(),
                stderr: stderr.to_vec(),
            }),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn err(error: WorkerError) -> Self {
        Self {
            output: Err(error),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn recorded_requests(&self) -> Vec<ProcessRequest> {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl Default for FakeProcessExec {
    fn default() -> Self {
        Self::ok(0, b"", b"")
    }
}

impl IoClient for FakeProcessExec {
    type Request = ProcessRequest;
    type Response = ProcessOutput;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request);
        self.output.clone()
    }
}

/// In-memory `WorkspaceFsRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct FakeWorkspaceFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl FakeWorkspaceFs {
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

impl IoClient for FakeWorkspaceFs {
    type Request = WorkspaceFsRequest;
    type Response = WorkspaceFsResponse;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            WorkspaceFsRequest::ReadBytes(path) => files
                .get(&path)
                .cloned()
                .map(WorkspaceFsResponse::Bytes)
                .ok_or_else(|| WorkerError::Protocol(format!("missing {}", path.display()))),
            WorkspaceFsRequest::WriteBytes { path, bytes } => {
                files.insert(path, bytes);
                Ok(WorkspaceFsResponse::Written)
            }
            WorkspaceFsRequest::Exists(path) => {
                Ok(WorkspaceFsResponse::Exists(files.contains_key(&path)))
            }
        }
    }
}

/// In-memory `WorkerStoreRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct FakeStore {
    leases: Arc<Mutex<VecDeque<Value>>>,
    checkpoints: Arc<Mutex<Vec<(String, String)>>>,
}

impl FakeStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_lease(&self, lease: Value) {
        self.leases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(lease);
    }

    pub fn checkpoints(&self) -> Vec<(String, String)> {
        self.checkpoints
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl IoClient for FakeStore {
    type Request = WorkerStoreRequest;
    type Response = WorkerStoreResponse;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            WorkerStoreRequest::Ping => Ok(WorkerStoreResponse::Ready),
            WorkerStoreRequest::Claim { .. } => Ok(WorkerStoreResponse::Claimed(
                self.leases
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .pop_front(),
            )),
            WorkerStoreRequest::Checkpoint { lease_id, summary } => {
                self.checkpoints
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push((lease_id, summary));
                Ok(WorkerStoreResponse::Checkpointed)
            }
        }
    }
}

/// In-memory `GitRunner` double returning scripted stdout.
#[derive(Clone, Debug)]
pub struct FakeGit {
    stdout: String,
    calls: Arc<Mutex<Vec<Vec<String>>>>,
}

impl FakeGit {
    pub fn returning(stdout: impl Into<String>) -> Self {
        Self {
            stdout: stdout.into(),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

impl Default for FakeGit {
    fn default() -> Self {
        Self::returning("")
    }
}

impl GitRunner for FakeGit {
    fn git(&mut self, _repo: &Path, args: &[&str]) -> Result<String, WorkerError> {
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(args.iter().map(|s| (*s).to_string()).collect());
        Ok(self.stdout.clone())
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub store: FakeStore,
}

#[derive(Clone, Debug)]
pub struct MemoryStoreFactory {
    store: FakeStore,
}

impl Factory<FakeStore> for MemoryStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<FakeStore, Self::Error> {
        Ok(self.store.clone())
    }
}

/// Stage in-memory upstream doubles satisfying `STORE_BINDING` and `USAGE_COLLECTOR_BINDING`.
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryStoreFactory>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[STORE_BINDING, USAGE_COLLECTOR_BINDING],
        &[],
        MemoryStoreFactory { store: seed.store },
    )
    .map_err(BootError::Registration)
}
