//! Composed dyn-compatible [`DiskOps`] trait over raw [`DynDiskIo`] cores.

use super::client::{DirectoryListing, DiskError, DiskRequest, DiskResponse, PermissionInspection};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::Arc;

/// Object-safe disk `IoClient` trait object alias.
pub type DynDiskIo =
    dyn IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError> + Send + Sync;

/// Dyn-compatible domain facade over a boot-selected disk `IoClient` core.
pub trait DiskOps: Send + Sync {
    /// Execute a prepared `DiskRequest` on the underlying `IoClient` core.
    fn execute(&self, request: DiskRequest) -> Result<DiskResponse, DiskError>;

    /// Query the session's current working directory.
    fn pwd(&self) -> Result<PathBuf, DiskError> {
        match self.execute(DiskRequest::Pwd)? {
            DiskResponse::WorkingDirectory(path) => Ok(path),
            other => unreachable!("unexpected DiskResponse for Pwd: {other:?}"),
        }
    }

    /// List direct entries in `path` without modifying the session cwd.
    fn list(&self, path: PathBuf) -> Result<DirectoryListing, DiskError> {
        match self.execute(DiskRequest::List { path })? {
            DiskResponse::Listed(listing) => Ok(listing),
            other => unreachable!("unexpected DiskResponse for List: {other:?}"),
        }
    }

    /// Change the session cwd to `path` and return the canonical path.
    fn change_directory(&self, path: PathBuf) -> Result<PathBuf, DiskError> {
        match self.execute(DiskRequest::ChangeDirectory { path })? {
            DiskResponse::DirectoryChanged(path) => Ok(path),
            other => unreachable!("unexpected DiskResponse for ChangeDirectory: {other:?}"),
        }
    }

    /// Inspect permissions for `path`.
    fn permissions(
        &self,
        path: PathBuf,
        follow_symlinks: bool,
    ) -> Result<PermissionInspection, DiskError> {
        match self.execute(DiskRequest::Permissions {
            path,
            follow_symlinks,
        })? {
            DiskResponse::Permissions(inspection) => Ok(inspection),
            other => unreachable!("unexpected DiskResponse for Permissions: {other:?}"),
        }
    }

    /// Access the underlying raw `IoClient` handle.
    fn raw(&self) -> &Arc<DynDiskIo>;
}

/// Standard [`DiskOps`] implementation backed by `Arc<DynDiskIo>`.
#[derive(Clone)]
pub struct DiskService {
    io: Arc<DynDiskIo>,
}

impl std::fmt::Debug for DiskService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiskService").finish_non_exhaustive()
    }
}

impl DiskService {
    /// Wrap any `IoClient` core into a [`DiskService`].
    pub fn from_io<C>(client: C) -> Self
    where
        C: IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError>
            + Send
            + Sync
            + 'static,
    {
        Self {
            io: Arc::new(client),
        }
    }

    /// Construct from an existing `Arc<DynDiskIo>`.
    pub fn new(io: Arc<DynDiskIo>) -> Self {
        Self { io }
    }
}

impl DiskOps for DiskService {
    fn execute(&self, request: DiskRequest) -> Result<DiskResponse, DiskError> {
        self.io.execute(request)
    }

    fn raw(&self) -> &Arc<DynDiskIo> {
        &self.io
    }
}
