//! In-memory doubles for `forge-asset-pipeline::boot`.

use super::{BootError, FS_BINDING, PROCESS_BINDING, SERVICE_BINDING};
use crate::error::CookError;
use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.asset_cook.memory";

/// In-memory `AssetFsRequest` `IoClient` double.
#[derive(Clone, Default, Debug)]
pub struct MemoryAssetFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemoryAssetFs {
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

impl IoClient for MemoryAssetFs {
    type Request = AssetFsRequest;
    type Response = AssetFsResponse;
    type Error = CookError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            AssetFsRequest::ReadBytes(p) => files
                .get(&p)
                .cloned()
                .map(AssetFsResponse::Bytes)
                .ok_or_else(|| CookError::Io(format!("missing {}", p.display()))),
            AssetFsRequest::WriteBytes { path, bytes } => {
                files.insert(path, bytes);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CopyFile { from, to } => {
                let bytes = files
                    .get(&from)
                    .cloned()
                    .ok_or_else(|| CookError::Io(format!("missing {}", from.display())))?;
                files.insert(to, bytes);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CreateDirAll(_)
            | AssetFsRequest::SymlinkDir { .. }
            | AssetFsRequest::RemoveDir(_)
            | AssetFsRequest::RemoveDirAll(_) => Ok(AssetFsResponse::Unit),
            AssetFsRequest::ListDir(dir) => {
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
                Ok(AssetFsResponse::Entries(names))
            }
            AssetFsRequest::IsDir(_) | AssetFsRequest::IsSymlink(_) => {
                Ok(AssetFsResponse::Bool(false))
            }
            AssetFsRequest::Exists(p) => Ok(AssetFsResponse::Bool(files.contains_key(&p))),
            AssetFsRequest::ReadLink(p) => Ok(AssetFsResponse::Path(p)),
            AssetFsRequest::Rename { from, to } => {
                if let Some(b) = files.remove(&from) {
                    files.insert(to, b);
                }
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CreateTempDir { parent, prefix } => {
                Ok(AssetFsResponse::Path(parent.join(prefix)))
            }
            AssetFsRequest::ResolveExecutable(name) => {
                Ok(AssetFsResponse::OptionalPath(Some(PathBuf::from(name))))
            }
        }
    }
}

/// In-memory `RasterProcRequest` `IoClient` double.
#[derive(Clone, Debug)]
pub struct MemoryRasterProcess {
    stdout: String,
}

impl MemoryRasterProcess {
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self {
            stdout: stdout.into(),
        }
    }
}

impl Default for MemoryRasterProcess {
    fn default() -> Self {
        Self::ok("")
    }
}

impl IoClient for MemoryRasterProcess {
    type Request = RasterProcRequest;
    type Response = RasterProcResponse;
    type Error = CookError;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(RasterProcResponse {
            exit_code: 0,
            stdout: self.stdout.clone(),
            stderr: String::new(),
        })
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub fs: MemoryAssetFs,
    pub process: MemoryRasterProcess,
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
    pub fs: MemoryFactory<MemoryAssetFs>,
    pub process: MemoryFactory<MemoryRasterProcess>,
}

/// Stage in-memory doubles for `forge-asset-pipeline` (`requires: &[]`).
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
