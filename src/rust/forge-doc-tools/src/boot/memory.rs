//! In-memory doubles for `forge-doc-tools::boot`.

use super::{BootError, FS_BINDING, PROCESS_BINDING, SERVICE_BINDING};
use crate::ports::{DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.doc_tools.memory";

/// In-memory `DocFsRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryDocFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemoryDocFs {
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

impl IoClient for MemoryDocFs {
    type Request = DocFsRequest;
    type Response = DocFsResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            DocFsRequest::ReadBytes(path) => files
                .get(&path)
                .cloned()
                .map(DocFsResponse::Bytes)
                .ok_or_else(|| DocError::Io(format!("missing {}", path.display()))),
            DocFsRequest::WriteBytes { path, bytes } => {
                files.insert(path, bytes);
                Ok(DocFsResponse::Unit)
            }
            DocFsRequest::CopyFile { from, to } => {
                let bytes = files
                    .get(&from)
                    .cloned()
                    .ok_or_else(|| DocError::Io(format!("missing {}", from.display())))?;
                files.insert(to, bytes);
                Ok(DocFsResponse::Unit)
            }
            DocFsRequest::CreateDirAll(_) | DocFsRequest::RemoveDirAll(_) => {
                Ok(DocFsResponse::Unit)
            }
            DocFsRequest::IsFile(path) => Ok(DocFsResponse::Bool(files.contains_key(&path))),
            DocFsRequest::IsSymlink(_) => Ok(DocFsResponse::Bool(false)),
            DocFsRequest::CreateTempDir { prefix } => {
                Ok(DocFsResponse::Path(PathBuf::from(format!("/mem/{prefix}"))))
            }
        }
    }
}

/// In-memory `DocProcRequest` `IoClient` double.
#[derive(Clone, Debug)]
pub struct MemoryDocProcess {
    stdout: String,
    recorded: Arc<Mutex<Vec<DocProcRequest>>>,
}

impl MemoryDocProcess {
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self {
            stdout: stdout.into(),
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

impl Default for MemoryDocProcess {
    fn default() -> Self {
        Self::ok("")
    }
}

impl IoClient for MemoryDocProcess {
    type Request = DocProcRequest;
    type Response = DocProcResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.recorded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request);
        Ok(DocProcResponse {
            exit_code: 0,
            stdout: self.stdout.clone(),
            stderr: String::new(),
        })
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub fs: MemoryDocFs,
    pub process: MemoryDocProcess,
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
    pub fs: MemoryFactory<MemoryDocFs>,
    pub process: MemoryFactory<MemoryDocProcess>,
}

/// Stage in-memory doubles for `forge-doc-tools` (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[FS_BINDING, PROCESS_BINDING, SERVICE_BINDING],
        &[],
        MemoryFactories {
            fs: MemoryFactory(seed.fs),
            process: MemoryFactory(seed.process),
        },
    )
    .map_err(BootError::Registration)
}
