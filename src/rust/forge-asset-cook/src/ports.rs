//! Driven `IoClient` ports and native filesystem adapter for `forge-asset-cook`.

use crate::error::CookError;
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Filesystem operations required by `forge-asset-cook`.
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

/// Typed responses returned by the `forge-asset-cook` filesystem `IoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetFsResponse {
    Bytes(Vec<u8>),
    Entries(Vec<String>),
    Bool(bool),
    Path(PathBuf),
    OptionalPath(Option<PathBuf>),
    Unit,
}

/// Production filesystem adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemAssetFs;

impl IoClient for SystemAssetFs {
    type Request = AssetFsRequest;
    type Response = AssetFsResponse;
    type Error = CookError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            AssetFsRequest::ReadBytes(p) => fs::read(&p)
                .map(AssetFsResponse::Bytes)
                .map_err(|e| CookError::Io(format!("read {}: {e}", p.display()))),
            AssetFsRequest::WriteBytes { path, bytes } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            CookError::Io(format!("create_dir_all {}: {e}", parent.display()))
                        })?;
                    }
                }
                fs::write(&path, bytes)
                    .map(|()| AssetFsResponse::Unit)
                    .map_err(|e| CookError::Io(format!("write {}: {e}", path.display())))
            }
            AssetFsRequest::CopyFile { from, to } => {
                if let Some(parent) = to.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            CookError::Io(format!("create_dir_all {}: {e}", parent.display()))
                        })?;
                    }
                }
                fs::copy(&from, &to)
                    .map(|_| AssetFsResponse::Unit)
                    .map_err(|e| {
                        CookError::Io(format!("copy {} -> {}: {e}", from.display(), to.display()))
                    })
            }
            AssetFsRequest::CreateDirAll(p) => fs::create_dir_all(&p)
                .map(|()| AssetFsResponse::Unit)
                .map_err(|e| CookError::Io(format!("create_dir_all {}: {e}", p.display()))),
            AssetFsRequest::ListDir(p) => {
                let mut entries = Vec::new();
                for entry in fs::read_dir(&p)
                    .map_err(|e| CookError::Io(format!("read_dir {}: {e}", p.display())))?
                {
                    let entry = entry.map_err(|e| CookError::Io(e.to_string()))?;
                    if let Some(name) = entry.file_name().to_str() {
                        entries.push(name.to_string());
                    }
                }
                entries.sort();
                Ok(AssetFsResponse::Entries(entries))
            }
            AssetFsRequest::IsDir(p) => Ok(AssetFsResponse::Bool(p.is_dir())),
            AssetFsRequest::IsSymlink(p) => match fs::symlink_metadata(&p) {
                Ok(m) => Ok(AssetFsResponse::Bool(m.file_type().is_symlink())),
                Err(_) => Ok(AssetFsResponse::Bool(false)),
            },
            AssetFsRequest::Exists(p) => {
                Ok(AssetFsResponse::Bool(fs::symlink_metadata(&p).is_ok()))
            }
            AssetFsRequest::ReadLink(p) => fs::read_link(&p)
                .map(AssetFsResponse::Path)
                .map_err(|e| CookError::Io(format!("read_link {}: {e}", p.display()))),
            AssetFsRequest::SymlinkDir { target, link } => {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(&target, &link).map_err(|e| {
                        CookError::Io(format!(
                            "symlink {} -> {}: {e}",
                            link.display(),
                            target.display()
                        ))
                    })?;
                }
                #[cfg(not(unix))]
                {
                    return Err(CookError::Io("directory symlinks require unix".into()));
                }
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::Rename { from, to } => fs::rename(&from, &to)
                .map(|()| AssetFsResponse::Unit)
                .map_err(|e| {
                    CookError::Io(format!(
                        "rename {} -> {}: {e}",
                        from.display(),
                        to.display()
                    ))
                }),
            AssetFsRequest::RemoveDir(p) => fs::remove_dir(&p)
                .map(|()| AssetFsResponse::Unit)
                .map_err(|e| CookError::Io(format!("remove_dir {}: {e}", p.display()))),
            AssetFsRequest::RemoveDirAll(p) => {
                if p.exists() {
                    fs::remove_dir_all(&p).map_err(|e| {
                        CookError::Io(format!("remove_dir_all {}: {e}", p.display()))
                    })?;
                }
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CreateTempDir { parent, prefix } => {
                fs::create_dir_all(&parent).map_err(|e| {
                    CookError::Io(format!("create_dir_all {}: {e}", parent.display()))
                })?;
                let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
                let dir = parent.join(format!("{prefix}{}-{seq}", std::process::id()));
                fs::create_dir_all(&dir)
                    .map_err(|e| CookError::Io(format!("create_dir_all {}: {e}", dir.display())))?;
                Ok(AssetFsResponse::Path(dir))
            }
            AssetFsRequest::ResolveExecutable(name) => {
                Ok(AssetFsResponse::OptionalPath(which_on_path(&name)))
            }
        }
    }
}

fn which_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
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
