//! Composed dyn-compatible [`FsOps`] trait over raw [`DynFsIo`] cores.

use super::types::{FsError, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

/// Object-safe filesystem `IoClient` trait object alias.
pub type DynFsIo =
    dyn IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Send + Sync;

/// Dyn-compatible domain facade over a boot-selected filesystem `IoClient` core.
pub trait FsOps: Send + Sync {
    /// Execute a prepared `FsRequest` on the underlying `IoClient` core.
    fn execute(&self, request: FsRequest) -> Result<FsResponse, FsError>;

    /// Read raw bytes from `path`.
    fn read_bytes(&self, path: PathBuf) -> Result<Vec<u8>, FsError> {
        match self.execute(FsRequest::ReadBytes(path))? {
            FsResponse::Bytes(bytes) => Ok(bytes),
            other => unreachable!("unexpected FsResponse for ReadBytes: {other:?}"),
        }
    }

    /// Write raw `bytes` to `path`, creating missing parent directories.
    fn write_bytes(&self, path: PathBuf, bytes: Vec<u8>) -> Result<(), FsError> {
        match self.execute(FsRequest::WriteBytes { path, bytes })? {
            FsResponse::Unit => Ok(()),
            other => unreachable!("unexpected FsResponse for WriteBytes: {other:?}"),
        }
    }

    /// Check whether `path` exists.
    fn exists(&self, path: PathBuf) -> Result<bool, FsError> {
        match self.execute(FsRequest::Exists(path))? {
            FsResponse::Bool(flag) => Ok(flag),
            other => unreachable!("unexpected FsResponse for Exists: {other:?}"),
        }
    }

    /// Check whether `path` is a regular file.
    fn is_file(&self, path: PathBuf) -> Result<bool, FsError> {
        match self.execute(FsRequest::IsFile(path))? {
            FsResponse::Bool(flag) => Ok(flag),
            other => unreachable!("unexpected FsResponse for IsFile: {other:?}"),
        }
    }

    /// Check whether `path` is a directory.
    fn is_dir(&self, path: PathBuf) -> Result<bool, FsError> {
        match self.execute(FsRequest::IsDir(path))? {
            FsResponse::Bool(flag) => Ok(flag),
            other => unreachable!("unexpected FsResponse for IsDir: {other:?}"),
        }
    }

    /// List direct entry names in `path`.
    fn list_dir(&self, path: PathBuf) -> Result<Vec<String>, FsError> {
        match self.execute(FsRequest::ListDir(path))? {
            FsResponse::Entries(entries) => Ok(entries),
            other => unreachable!("unexpected FsResponse for ListDir: {other:?}"),
        }
    }

    /// Access the underlying raw `IoClient` handle.
    fn raw(&self) -> &Arc<DynFsIo>;
}

/// Standard [`FsOps`] implementation backed by `Arc<DynFsIo>`.
#[derive(Clone)]
pub struct FsService {
    io: Arc<DynFsIo>,
}

impl std::fmt::Debug for FsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FsService").finish_non_exhaustive()
    }
}

impl FsService {
    /// Wrap any `IoClient` core into an [`FsService`].
    pub fn from_io<C>(client: C) -> Self
    where
        C: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError>
            + Send
            + Sync
            + 'static,
    {
        Self {
            io: Arc::new(client),
        }
    }

    /// Construct from an existing `Arc<DynFsIo>`.
    pub fn new(io: Arc<DynFsIo>) -> Self {
        Self { io }
    }
}

impl FsOps for FsService {
    fn execute(&self, request: FsRequest) -> Result<FsResponse, FsError> {
        self.io.execute(request)
    }

    fn raw(&self) -> &Arc<DynFsIo> {
        &self.io
    }
}
