//! Driven `IoClient` port contracts for `forge-asset-pipeline`.

use std::collections::BTreeMap;
use std::path::PathBuf;

pub use super::strategies::fs::SystemAssetFs;

/// Filesystem operations required by `forge-asset-pipeline`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetFsRequest {
    ReadBytes(PathBuf),
    WriteBytes { path: PathBuf, bytes: Vec<u8> },
    CopyFile { from: PathBuf, to: PathBuf },
    CreateDirAll(PathBuf),
    ListDir(PathBuf),
    IsDir(PathBuf),
    IsSymlink(PathBuf),
    Exists(PathBuf),
    ReadLink(PathBuf),
    SymlinkDir { target: PathBuf, link: PathBuf },
    Rename { from: PathBuf, to: PathBuf },
    RemoveDir(PathBuf),
    RemoveDirAll(PathBuf),
    CreateTempDir { parent: PathBuf, prefix: String },
    ResolveExecutable(String),
}

/// Typed responses returned by the `forge-asset-pipeline` filesystem `IoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetFsResponse {
    Bytes(Vec<u8>),
    Entries(Vec<String>),
    Bool(bool),
    Path(PathBuf),
    OptionalPath(Option<PathBuf>),
    Unit,
}

/// Bounded external rasterizer subprocess request (`gdk-pixbuf-thumbnailer`, `magick`/`convert`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterProcRequest {
    pub program: String,
    pub args: Vec<String>,
    pub env_overrides: BTreeMap<String, String>,
}

/// Captured stdout/stderr/exit status from external rasterizer subprocesses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterProcResponse {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}
