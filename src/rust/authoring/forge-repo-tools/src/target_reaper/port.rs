//! Narrow `IoClient` filesystem and clock port for `target_reaper`, plus
//! native (`SystemTargetReapFs`) and deterministic in-memory (`MemoryTargetReapFs`) adapters.

use crate::error::RepoToolError;
use forge_core::io_client::IoClient;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Classification of a filesystem entry inspected without following symlinks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReapEntryKind {
    Missing,
    File,
    Directory,
    Symlink,
    Other,
}

/// Metadata returned by `TargetReapFsRequest::InspectEntry`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReapEntryStat {
    pub kind: ReapEntryKind,
    pub len: u64,
    pub mtime_secs: u64,
    pub executable: bool,
}

impl ReapEntryStat {
    pub fn missing() -> Self {
        Self {
            kind: ReapEntryKind::Missing,
            len: 0,
            mtime_secs: 0,
            executable: false,
        }
    }
}

/// Typed requests for the Cargo target reaper `IoClient` port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetReapFsRequest {
    NowUnixSecs,
    InspectEntry(PathBuf),
    ReadHeader { path: PathBuf, max_bytes: usize },
    ListDir(PathBuf),
    RemoveFile(PathBuf),
    RemoveDirAll(PathBuf),
}

/// Typed responses from the Cargo target reaper `IoClient` port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetReapFsResponse {
    UnixSecs(u64),
    Stat(ReapEntryStat),
    Bytes(Vec<u8>),
    Entries(Vec<String>),
    Unit,
}

/// Production filesystem adapter using `symlink_metadata` (never following symlinks).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemTargetReapFs;

impl IoClient for SystemTargetReapFs {
    type Request = TargetReapFsRequest;
    type Response = TargetReapFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            TargetReapFsRequest::NowUnixSecs => {
                let secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                Ok(TargetReapFsResponse::UnixSecs(secs))
            }
            TargetReapFsRequest::InspectEntry(path) => match fs::symlink_metadata(&path) {
                Ok(meta) => {
                    let ft = meta.file_type();
                    let kind = if ft.is_symlink() {
                        ReapEntryKind::Symlink
                    } else if ft.is_file() {
                        ReapEntryKind::File
                    } else if ft.is_dir() {
                        ReapEntryKind::Directory
                    } else {
                        ReapEntryKind::Other
                    };
                    let mtime_secs = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let executable = is_executable_metadata(&meta, kind == ReapEntryKind::File);
                    Ok(TargetReapFsResponse::Stat(ReapEntryStat {
                        kind,
                        len: if kind == ReapEntryKind::File {
                            meta.len()
                        } else {
                            0
                        },
                        mtime_secs,
                        executable,
                    }))
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    Ok(TargetReapFsResponse::Stat(ReapEntryStat::missing()))
                }
                Err(err) => Err(RepoToolError::Io(format!(
                    "symlink_metadata {}: {err}",
                    path.display()
                ))),
            },
            TargetReapFsRequest::ReadHeader { path, max_bytes } => {
                let meta = fs::symlink_metadata(&path).map_err(|err| {
                    RepoToolError::Io(format!("symlink_metadata {}: {err}", path.display()))
                })?;
                if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                    return Err(RepoToolError::Io(format!(
                        "refusing to read non-regular file {}",
                        path.display()
                    )));
                }
                let mut buf = Vec::new();
                File::open(&path)
                    .map_err(|err| RepoToolError::Io(format!("open {}: {err}", path.display())))?
                    .take(max_bytes as u64)
                    .read_to_end(&mut buf)
                    .map_err(|err| RepoToolError::Io(format!("read {}: {err}", path.display())))?;
                Ok(TargetReapFsResponse::Bytes(buf))
            }
            TargetReapFsRequest::ListDir(path) => {
                let mut names = Vec::new();
                for entry in fs::read_dir(&path).map_err(|err| {
                    RepoToolError::Io(format!("read_dir {}: {err}", path.display()))
                })? {
                    let entry = entry.map_err(|err| RepoToolError::Io(err.to_string()))?;
                    if let Some(name) = entry.file_name().to_str() {
                        names.push(name.to_string());
                    }
                }
                names.sort();
                Ok(TargetReapFsResponse::Entries(names))
            }
            TargetReapFsRequest::RemoveFile(path) => {
                let meta = fs::symlink_metadata(&path).map_err(|err| {
                    RepoToolError::Io(format!("symlink_metadata {}: {err}", path.display()))
                })?;
                if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                    return Err(RepoToolError::Io(format!(
                        "refusing RemoveFile on non-regular entry {}",
                        path.display()
                    )));
                }
                fs::remove_file(&path).map_err(|err| {
                    RepoToolError::Io(format!("remove_file {}: {err}", path.display()))
                })?;
                Ok(TargetReapFsResponse::Unit)
            }
            TargetReapFsRequest::RemoveDirAll(path) => {
                let meta = fs::symlink_metadata(&path).map_err(|err| {
                    RepoToolError::Io(format!("symlink_metadata {}: {err}", path.display()))
                })?;
                if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                    return Err(RepoToolError::Io(format!(
                        "refusing RemoveDirAll on non-directory entry {}",
                        path.display()
                    )));
                }
                fs::remove_dir_all(&path).map_err(|err| {
                    RepoToolError::Io(format!("remove_dir_all {}: {err}", path.display()))
                })?;
                Ok(TargetReapFsResponse::Unit)
            }
        }
    }
}

#[cfg(unix)]
fn is_executable_metadata(meta: &fs::Metadata, is_file: bool) -> bool {
    use std::os::unix::fs::PermissionsExt;
    is_file && (meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_metadata(_meta: &fs::Metadata, is_file: bool) -> bool {
    is_file
}

#[derive(Clone, Debug)]
struct MemNode {
    kind: ReapEntryKind,
    bytes: Vec<u8>,
    len: u64,
    mtime_secs: u64,
    executable: bool,
}

#[derive(Default, Debug)]
struct MemState {
    now_secs: u64,
    nodes: BTreeMap<PathBuf, MemNode>,
    calls: Vec<TargetReapFsRequest>,
}

/// Deterministic in-memory `IoClient` double for unit, component, and `forge-scene` BDD tests.
#[derive(Clone, Default, Debug)]
pub struct MemoryTargetReapFs {
    state: Arc<Mutex<MemState>>,
}

impl MemoryTargetReapFs {
    pub fn with_now_secs(now_secs: u64) -> Self {
        let fs = Self::default();
        fs.set_now_secs(now_secs);
        fs
    }

    pub fn set_now_secs(&self, now_secs: u64) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .now_secs = now_secs;
    }

    pub fn seed_file(
        &self,
        path: impl Into<PathBuf>,
        bytes: impl Into<Vec<u8>>,
        mtime_secs: u64,
        executable: bool,
    ) {
        let bytes = bytes.into();
        let len = bytes.len() as u64;
        self.seed_sized_file(path, bytes, len, mtime_secs, executable);
    }

    /// Seed a virtual file with simulated `len` bytes without allocating gigabytes in RAM.
    pub fn seed_sized_file(
        &self,
        path: impl Into<PathBuf>,
        header_bytes: impl Into<Vec<u8>>,
        simulated_len: u64,
        mtime_secs: u64,
        executable: bool,
    ) {
        let path = path.into();
        let bytes = header_bytes.into();
        let len = simulated_len.max(bytes.len() as u64);
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        Self::ensure_ancestors(&mut guard.nodes, &path, mtime_secs);
        guard.nodes.insert(
            path,
            MemNode {
                kind: ReapEntryKind::File,
                bytes,
                len,
                mtime_secs,
                executable,
            },
        );
    }

    pub fn seed_dir(&self, path: impl Into<PathBuf>, mtime_secs: u64) {
        let path = path.into();
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        Self::ensure_ancestors(&mut guard.nodes, &path, mtime_secs);
        guard.nodes.insert(
            path,
            MemNode {
                kind: ReapEntryKind::Directory,
                bytes: Vec::new(),
                len: 0,
                mtime_secs,
                executable: false,
            },
        );
    }

    pub fn seed_symlink(&self, path: impl Into<PathBuf>, mtime_secs: u64) {
        let path = path.into();
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        Self::ensure_ancestors(&mut guard.nodes, &path, mtime_secs);
        guard.nodes.insert(
            path,
            MemNode {
                kind: ReapEntryKind::Symlink,
                bytes: Vec::new(),
                len: 0,
                mtime_secs,
                executable: false,
            },
        );
    }

    pub fn exists(&self, path: impl AsRef<Path>) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .nodes
            .contains_key(path.as_ref())
    }

    pub fn recorded_requests(&self) -> Vec<TargetReapFsRequest> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .calls
            .clone()
    }

    fn ensure_ancestors(nodes: &mut BTreeMap<PathBuf, MemNode>, path: &Path, mtime_secs: u64) {
        let mut ancestors = Vec::new();
        let mut cursor = path.parent();
        while let Some(parent) = cursor {
            if parent.as_os_str().is_empty() {
                break;
            }
            ancestors.push(parent.to_path_buf());
            cursor = parent.parent();
        }
        for dir in ancestors.into_iter().rev() {
            nodes.entry(dir).or_insert(MemNode {
                kind: ReapEntryKind::Directory,
                bytes: Vec::new(),
                len: 0,
                mtime_secs,
                executable: false,
            });
        }
    }
}

impl IoClient for MemoryTargetReapFs {
    type Request = TargetReapFsRequest;
    type Response = TargetReapFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.calls.push(request.clone());
        match request {
            TargetReapFsRequest::NowUnixSecs => Ok(TargetReapFsResponse::UnixSecs(guard.now_secs)),
            TargetReapFsRequest::InspectEntry(path) => {
                let stat = match guard.nodes.get(&path) {
                    Some(node) => ReapEntryStat {
                        kind: node.kind,
                        len: node.len,
                        mtime_secs: node.mtime_secs,
                        executable: node.executable,
                    },
                    None => ReapEntryStat::missing(),
                };
                Ok(TargetReapFsResponse::Stat(stat))
            }
            TargetReapFsRequest::ReadHeader { path, max_bytes } => match guard.nodes.get(&path) {
                Some(node) if node.kind == ReapEntryKind::File => {
                    let end = node.bytes.len().min(max_bytes);
                    Ok(TargetReapFsResponse::Bytes(node.bytes[..end].to_vec()))
                }
                Some(_) => Err(RepoToolError::Io(format!(
                    "non-regular file {}",
                    path.display()
                ))),
                None => Err(RepoToolError::Io(format!("missing {}", path.display()))),
            },
            TargetReapFsRequest::ListDir(dir) => {
                let mut names = BTreeSet::new();
                for candidate in guard.nodes.keys() {
                    if candidate == &dir {
                        continue;
                    }
                    if let Ok(rel) = candidate.strip_prefix(&dir) {
                        if let Some(first) = rel.components().next() {
                            if let Some(s) = first.as_os_str().to_str() {
                                names.insert(s.to_string());
                            }
                        }
                    }
                }
                Ok(TargetReapFsResponse::Entries(names.into_iter().collect()))
            }
            TargetReapFsRequest::RemoveFile(path) => match guard.nodes.get(&path) {
                Some(node) if node.kind == ReapEntryKind::File => {
                    guard.nodes.remove(&path);
                    Ok(TargetReapFsResponse::Unit)
                }
                _ => Err(RepoToolError::Io(format!(
                    "cannot remove non-file {}",
                    path.display()
                ))),
            },
            TargetReapFsRequest::RemoveDirAll(dir) => match guard.nodes.get(&dir) {
                Some(node) if node.kind == ReapEntryKind::Directory => {
                    let doomed: Vec<PathBuf> = guard
                        .nodes
                        .keys()
                        .filter(|p| p.starts_with(&dir))
                        .cloned()
                        .collect();
                    for path in doomed {
                        guard.nodes.remove(&path);
                    }
                    Ok(TargetReapFsResponse::Unit)
                }
                _ => Err(RepoToolError::Io(format!(
                    "cannot remove_dir_all non-directory {}",
                    dir.display()
                ))),
            },
        }
    }
}
