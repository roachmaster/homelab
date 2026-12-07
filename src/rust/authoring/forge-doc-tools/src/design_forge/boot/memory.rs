//! In-memory doubles for `forge-design-forge::boot`.

use super::{BootError, FS_BINDING, LLM_BINDING, SERVICE_BINDING};
use crate::design_forge::ports::{
    FsError, FsRequest, FsResponse, LlmError, LlmRequest, LlmResponse,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.design_forge.memory";

/// In-memory `FsRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryFsClient {
    files: Arc<Mutex<BTreeMap<PathBuf, String>>>,
}

impl MemoryFsClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed(&self, path: impl Into<PathBuf>, content: impl Into<String>) {
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path.into(), content.into());
    }
}

impl IoClient for MemoryFsClient {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            FsRequest::ListDir(dir) => {
                let mut names: Vec<String> = files
                    .keys()
                    .filter_map(|p| {
                        if p.parent() == Some(dir.as_path()) {
                            p.file_name().and_then(|n| n.to_str()).map(str::to_string)
                        } else {
                            None
                        }
                    })
                    .collect();
                names.sort();
                names.dedup();
                Ok(FsResponse::Entries(names))
            }
            FsRequest::ReadText(path) => files
                .get(&path)
                .cloned()
                .map(FsResponse::Text)
                .ok_or_else(|| FsError(format!("missing {}", path.display()))),
            FsRequest::WriteText { path, content } => {
                files.insert(path, content);
                Ok(FsResponse::Unit)
            }
            FsRequest::AppendText { path, content } => {
                files.entry(path).or_default().push_str(&content);
                Ok(FsResponse::Unit)
            }
            FsRequest::CreateDirAll(_) => Ok(FsResponse::Unit),
            FsRequest::Exists(path) => Ok(FsResponse::Bool(files.contains_key(&path))),
        }
    }
}

/// In-memory `LlmRequest` `IoClient` double.
#[derive(Clone, Debug)]
pub struct MemoryLlmClient {
    reply: String,
}

impl MemoryLlmClient {
    pub fn returning(reply: impl Into<String>) -> Self {
        Self {
            reply: reply.into(),
        }
    }
}

impl Default for MemoryLlmClient {
    fn default() -> Self {
        Self::returning("pub fn stub() {}")
    }
}

impl IoClient for MemoryLlmClient {
    type Request = LlmRequest;
    type Response = LlmResponse;
    type Error = LlmError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            LlmRequest::ChatCompletion { .. } => Ok(LlmResponse::Completion {
                content: self.reply.clone(),
                finish_reason: Some("stop".into()),
                elapsed_secs: 0.01,
            }),
            LlmRequest::EraseSlot { .. } => Ok(LlmResponse::SlotErased {
                http_status: Some(200),
                body: String::new(),
            }),
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub fs: MemoryFsClient,
    pub llm: MemoryLlmClient,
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
    pub fs: MemoryFactory<MemoryFsClient>,
    pub llm: MemoryFactory<MemoryLlmClient>,
}

/// Stage in-memory doubles for `forge-design-forge` (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[FS_BINDING, LLM_BINDING, SERVICE_BINDING],
        &[],
        MemoryFactories {
            fs: MemoryFactory(seed.fs),
            llm: MemoryFactory(seed.llm),
        },
    )
    .map_err(BootError::Registration)
}
