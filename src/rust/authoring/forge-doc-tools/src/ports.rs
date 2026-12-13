//! Driven `IoClient` contracts and filesystem adapter for `forge-doc-tools`.

use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Typed error type for `forge-doc-tools`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocError {
    Config(String),
    Io(String),
    Validation(String),
    Process(String),
}

impl fmt::Display for DocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(m) => write!(f, "configuration error: {m}"),
            Self::Io(m) => write!(f, "I/O error: {m}"),
            Self::Validation(m) => write!(f, "{m}"),
            Self::Process(m) => write!(f, "process error: {m}"),
        }
    }
}

impl std::error::Error for DocError {}

/// Filesystem operations required by `forge-doc-tools`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocFsRequest {
    ReadBytes(PathBuf),
    WriteBytes { path: PathBuf, bytes: Vec<u8> },
    CopyFile { from: PathBuf, to: PathBuf },
    CreateDirAll(PathBuf),
    IsFile(PathBuf),
    IsSymlink(PathBuf),
    CreateTempDir { prefix: String },
    RemoveDirAll(PathBuf),
}

/// Responses returned by the `forge-doc-tools` filesystem `IoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocFsResponse {
    Bytes(Vec<u8>),
    Bool(bool),
    Path(PathBuf),
    Unit,
}

/// Production filesystem adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDocFs;

impl IoClient for SystemDocFs {
    type Request = DocFsRequest;
    type Response = DocFsResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            DocFsRequest::ReadBytes(path) => fs::read(&path)
                .map(DocFsResponse::Bytes)
                .map_err(|e| DocError::Io(format!("read {}: {e}", path.display()))),
            DocFsRequest::WriteBytes { path, bytes } => {
                let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
                if let Some(parent) = parent {
                    fs::create_dir_all(parent).map_err(|e| {
                        DocError::Io(format!("create_dir_all {}: {e}", parent.display()))
                    })?;
                }
                let stage_dir = parent.unwrap_or_else(|| Path::new("."));
                let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
                let tmp =
                    stage_dir.join(format!(".forge-doc-tools-tmp-{}-{n}", std::process::id()));
                fs::write(&tmp, bytes).map_err(|e| {
                    let _ = fs::remove_file(&tmp);
                    DocError::Io(format!("write {}: {e}", path.display()))
                })?;
                fs::rename(&tmp, &path).map_err(|e| {
                    let _ = fs::remove_file(&tmp);
                    DocError::Io(format!("replace {}: {e}", path.display()))
                })?;
                Ok(DocFsResponse::Unit)
            }
            DocFsRequest::CopyFile { from, to } => {
                if let Some(parent) = to.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            DocError::Io(format!("create_dir_all {}: {e}", parent.display()))
                        })?;
                    }
                }
                fs::copy(&from, &to)
                    .map(|_| DocFsResponse::Unit)
                    .map_err(|e| {
                        DocError::Io(format!("copy {} -> {}: {e}", from.display(), to.display()))
                    })
            }
            DocFsRequest::CreateDirAll(path) => fs::create_dir_all(&path)
                .map(|()| DocFsResponse::Unit)
                .map_err(|e| DocError::Io(format!("create_dir_all {}: {e}", path.display()))),
            DocFsRequest::IsFile(path) => Ok(DocFsResponse::Bool(path.is_file())),
            DocFsRequest::IsSymlink(path) => match fs::symlink_metadata(&path) {
                Ok(meta) => Ok(DocFsResponse::Bool(meta.file_type().is_symlink())),
                Err(_) => Ok(DocFsResponse::Bool(false)),
            },
            DocFsRequest::CreateTempDir { prefix } => {
                let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
                let dir = std::env::temp_dir().join(format!("{prefix}{}-{n}", std::process::id()));
                fs::create_dir_all(&dir)
                    .map_err(|e| DocError::Io(format!("create temp dir {}: {e}", dir.display())))?;
                Ok(DocFsResponse::Path(dir))
            }
            DocFsRequest::RemoveDirAll(path) => {
                if path.exists() {
                    fs::remove_dir_all(&path).map_err(|e| {
                        DocError::Io(format!("remove_dir_all {}: {e}", path.display()))
                    })?;
                }
                Ok(DocFsResponse::Unit)
            }
        }
    }
}

/// Bounded subprocess request executed by `DocProcessClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocProcRequest {
    pub program: String,
    pub args: Vec<String>,
    pub env_overrides: BTreeMap<String, String>,
}

/// Captured stdout/stderr/exit status from `DocProcessClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocProcResponse {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}
