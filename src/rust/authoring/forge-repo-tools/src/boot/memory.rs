//! In-memory doubles for `forge-repo-tools::boot`.

use super::{BootError, FS_BINDING, PROCESS_BINDING, QA_DRIVER_BINDING, SERVICE_BINDING};
use crate::error::RepoToolError;
use crate::ports::{
    QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
    RepoProcResponse,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.repo_tools.memory";

/// In-memory `RepoFsRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryRepoFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    calls: Arc<Mutex<Vec<RepoFsRequest>>>,
}

impl MemoryRepoFs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path.into(), bytes.into());
    }

    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    pub fn recorded_requests(&self) -> Vec<RepoFsRequest> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl IoClient for MemoryRepoFs {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request.clone());
        let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            RepoFsRequest::ReadBytes(p) => files
                .get(&p)
                .cloned()
                .map(RepoFsResponse::Bytes)
                .ok_or_else(|| RepoToolError::Io(format!("missing {}", p.display()))),
            RepoFsRequest::WriteBytes { path, bytes } => {
                files.insert(path, bytes);
                Ok(RepoFsResponse::Unit)
            }
            RepoFsRequest::IsFile(p) => Ok(RepoFsResponse::Bool(files.contains_key(&p))),
            RepoFsRequest::IsDir(dir) => {
                let has = files.keys().any(|p| p.starts_with(&dir));
                Ok(RepoFsResponse::Bool(has))
            }
            RepoFsRequest::IsSymlink(_) => Ok(RepoFsResponse::Bool(false)),
            RepoFsRequest::ReadLink(p) => Ok(RepoFsResponse::Path(p)),
            RepoFsRequest::FileLen(p) => files
                .get(&p)
                .map(|b| RepoFsResponse::Len(b.len() as u64))
                .ok_or_else(|| RepoToolError::Io(format!("missing {}", p.display()))),
            RepoFsRequest::ListDir(dir) => {
                let mut entries: Vec<String> = files
                    .keys()
                    .filter_map(|p| {
                        p.strip_prefix(&dir)
                            .ok()?
                            .components()
                            .next()?
                            .as_os_str()
                            .to_str()
                            .map(str::to_owned)
                    })
                    .collect();
                entries.sort();
                entries.dedup();
                Ok(RepoFsResponse::Entries(entries))
            }
            RepoFsRequest::WalkFiles { root, .. } => {
                let mut paths: Vec<PathBuf> = files
                    .keys()
                    .filter(|p| p.starts_with(&root))
                    .cloned()
                    .collect();
                paths.sort();
                Ok(RepoFsResponse::Paths(paths))
            }
            RepoFsRequest::CreateTempDir { parent, prefix } => {
                Ok(RepoFsResponse::Path(parent.join(prefix)))
            }
            RepoFsRequest::CopyTreeFollowRoot { .. } => Ok(RepoFsResponse::Unit),
            RepoFsRequest::FindExecutable(name) => {
                Ok(RepoFsResponse::OptPath(Some(PathBuf::from(name))))
            }
        }
    }
}

/// In-memory `RepoProcRequest` `IoClient` double with optional FIFO scripted
/// responses and call recording.
#[derive(Clone, Debug)]
pub struct MemoryRepoProcess {
    stdout: Vec<u8>,
    scripted: Arc<Mutex<VecDeque<Result<RepoProcResponse, RepoToolError>>>>,
    calls: Arc<Mutex<Vec<RepoProcRequest>>>,
}

impl MemoryRepoProcess {
    pub fn ok(stdout: &[u8]) -> Self {
        Self {
            stdout: stdout.to_vec(),
            scripted: Arc::new(Mutex::new(VecDeque::new())),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn push_response(&self, exit_code: i32, stdout: &[u8], stderr: &[u8]) {
        self.scripted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(Ok(RepoProcResponse {
                exit_code,
                stdout: stdout.to_vec(),
                stderr: stderr.to_vec(),
            }));
    }

    pub fn push_error(&self, err: RepoToolError) {
        self.scripted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(Err(err));
    }

    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    pub fn recorded_requests(&self) -> Vec<RepoProcRequest> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl Default for MemoryRepoProcess {
    fn default() -> Self {
        Self::ok(b"")
    }
}

impl IoClient for MemoryRepoProcess {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request);
        if let Some(next) = self
            .scripted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front()
        {
            return next;
        }
        Ok(RepoProcResponse {
            exit_code: 0,
            stdout: self.stdout.clone(),
            stderr: Vec::new(),
        })
    }
}

/// In-memory `QaDriverRequest` `IoClient` double.
#[derive(Clone, Copy, Debug)]
pub struct MemoryQaDriver {
    outcome: QaDriverOutcome,
}

impl MemoryQaDriver {
    pub fn returning(outcome: QaDriverOutcome) -> Self {
        Self { outcome }
    }
}

impl Default for MemoryQaDriver {
    fn default() -> Self {
        Self::returning(QaDriverOutcome::Passed)
    }
}

impl IoClient for MemoryQaDriver {
    type Request = QaDriverRequest;
    type Response = QaDriverOutcome;
    type Error = RepoToolError;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(self.outcome)
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub fs: MemoryRepoFs,
    pub process: MemoryRepoProcess,
    pub qa_driver: MemoryQaDriver,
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
    pub fs: MemoryFactory<MemoryRepoFs>,
    pub process: MemoryFactory<MemoryRepoProcess>,
    pub qa_driver: MemoryFactory<MemoryQaDriver>,
}

/// Stage in-memory doubles for `forge-repo-tools` (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[
            FS_BINDING,
            PROCESS_BINDING,
            QA_DRIVER_BINDING,
            SERVICE_BINDING,
        ],
        &[],
        MemoryFactories {
            fs: MemoryFactory(seed.fs),
            process: MemoryFactory(seed.process),
            qa_driver: MemoryFactory(seed.qa_driver),
        },
    )
    .map_err(BootError::Registration)
}
