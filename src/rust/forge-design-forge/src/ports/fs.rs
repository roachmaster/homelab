//! Filesystem `IoClient` port and the production `SystemFsClient` adapter.

use forge_core::io_client::IoClient;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

/// Filesystem operations required by `forge-design-forge`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsRequest {
    ListDir(PathBuf),
    ReadText(PathBuf),
    WriteText { path: PathBuf, content: String },
    AppendText { path: PathBuf, content: String },
    CreateDirAll(PathBuf),
    Exists(PathBuf),
}

/// Typed responses returned by the filesystem `IoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsResponse {
    Entries(Vec<String>),
    Text(String),
    Bool(bool),
    Unit,
}

/// Filesystem adapter error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsError(pub String);

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FsError {}

/// Production filesystem adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemFsClient;

impl IoClient for SystemFsClient {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            FsRequest::ListDir(path) => {
                let mut entries = Vec::new();
                let dir = fs::read_dir(&path)
                    .map_err(|e| FsError(format!("read_dir {}: {e}", path.display())))?;
                for entry in dir {
                    let entry = entry.map_err(|e| FsError(e.to_string()))?;
                    if let Some(name) = entry.file_name().to_str() {
                        entries.push(name.to_string());
                    }
                }
                entries.sort();
                Ok(FsResponse::Entries(entries))
            }
            FsRequest::ReadText(path) => fs::read_to_string(&path)
                .map(FsResponse::Text)
                .map_err(|e| FsError(format!("read {}: {e}", path.display()))),
            FsRequest::WriteText { path, content } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            FsError(format!("create_dir_all {}: {e}", parent.display()))
                        })?;
                    }
                }
                fs::write(&path, content)
                    .map(|()| FsResponse::Unit)
                    .map_err(|e| FsError(format!("write {}: {e}", path.display())))
            }
            FsRequest::AppendText { path, content } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            FsError(format!("create_dir_all {}: {e}", parent.display()))
                        })?;
                    }
                }
                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(|e| FsError(format!("open {}: {e}", path.display())))?;
                file.write_all(content.as_bytes())
                    .map(|()| FsResponse::Unit)
                    .map_err(|e| FsError(format!("append {}: {e}", path.display())))
            }
            FsRequest::CreateDirAll(path) => fs::create_dir_all(&path)
                .map(|()| FsResponse::Unit)
                .map_err(|e| FsError(format!("create_dir_all {}: {e}", path.display()))),
            FsRequest::Exists(path) => Ok(FsResponse::Bool(path.exists())),
        }
    }
}
