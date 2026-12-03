//! Driven `IoClient` ports and native filesystem adapter for `forge-repo-tools`.

use crate::error::RepoToolError;
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Filesystem operations required by `forge-repo-tools`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoFsRequest {
    ReadBytes(PathBuf),
    WriteBytes {
        path: PathBuf,
        bytes: Vec<u8>,
    },
    IsFile(PathBuf),
    IsDir(PathBuf),
    IsSymlink(PathBuf),
    ReadLink(PathBuf),
    FileLen(PathBuf),
    ListDir(PathBuf),
    WalkFiles {
        root: PathBuf,
        skip_dirs: Vec<String>,
    },
    CreateTempDir {
        parent: PathBuf,
        prefix: String,
    },
    CopyTreeFollowRoot {
        from: PathBuf,
        to: PathBuf,
        skip_names: Vec<String>,
    },
    FindExecutable(String),
}

/// Typed responses from the `forge-repo-tools` filesystem `IoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoFsResponse {
    Bytes(Vec<u8>),
    Bool(bool),
    Len(u64),
    Path(PathBuf),
    OptPath(Option<PathBuf>),
    Entries(Vec<String>),
    Paths(Vec<PathBuf>),
    Unit,
}

/// Production filesystem adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRepoFs;

impl IoClient for SystemRepoFs {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            RepoFsRequest::ReadBytes(p) => fs::read(&p)
                .map(RepoFsResponse::Bytes)
                .map_err(|e| RepoToolError::Io(format!("read {}: {e}", p.display()))),
            RepoFsRequest::WriteBytes { path, bytes } => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            RepoToolError::Io(format!("create_dir_all {}: {e}", parent.display()))
                        })?;
                    }
                }
                fs::write(&path, bytes)
                    .map(|()| RepoFsResponse::Unit)
                    .map_err(|e| RepoToolError::Io(format!("write {}: {e}", path.display())))
            }
            RepoFsRequest::IsFile(p) => Ok(RepoFsResponse::Bool(p.is_file())),
            RepoFsRequest::IsDir(p) => Ok(RepoFsResponse::Bool(p.is_dir())),
            RepoFsRequest::IsSymlink(p) => Ok(RepoFsResponse::Bool(
                fs::symlink_metadata(&p)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false),
            )),
            RepoFsRequest::ReadLink(p) => fs::read_link(&p)
                .map(RepoFsResponse::Path)
                .map_err(|e| RepoToolError::Io(format!("read_link {}: {e}", p.display()))),
            RepoFsRequest::FileLen(p) => fs::metadata(&p)
                .map(|m| RepoFsResponse::Len(m.len()))
                .map_err(|e| RepoToolError::Io(format!("metadata {}: {e}", p.display()))),
            RepoFsRequest::ListDir(p) => {
                let mut entries = Vec::new();
                for entry in fs::read_dir(&p)
                    .map_err(|e| RepoToolError::Io(format!("read_dir {}: {e}", p.display())))?
                {
                    let entry = entry.map_err(|e| RepoToolError::Io(e.to_string()))?;
                    if let Some(name) = entry.file_name().to_str() {
                        entries.push(name.to_string());
                    }
                }
                entries.sort();
                Ok(RepoFsResponse::Entries(entries))
            }
            RepoFsRequest::WalkFiles { root, skip_dirs } => {
                let mut out = Vec::new();
                walk_recursive(&root, &skip_dirs, &mut out)?;
                out.sort();
                Ok(RepoFsResponse::Paths(out))
            }
            RepoFsRequest::CreateTempDir { parent, prefix } => {
                fs::create_dir_all(&parent).map_err(|e| {
                    RepoToolError::Io(format!("create_dir_all {}: {e}", parent.display()))
                })?;
                let pid = std::process::id();
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                for _ in 0..64 {
                    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
                    let candidate = parent.join(format!("{prefix}{pid}-{nanos}-{seq}"));
                    match fs::create_dir(&candidate) {
                        Ok(()) => return Ok(RepoFsResponse::Path(candidate)),
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(e) => {
                            return Err(RepoToolError::Io(format!(
                                "create_dir {}: {e}",
                                candidate.display()
                            )));
                        }
                    }
                }
                Err(RepoToolError::Io(format!(
                    "failed to reserve unique temp directory in {}",
                    parent.display()
                )))
            }
            RepoFsRequest::CopyTreeFollowRoot {
                from,
                to,
                skip_names,
            } => {
                let resolved = fs::canonicalize(&from).map_err(|e| {
                    RepoToolError::Io(format!("canonicalize {}: {e}", from.display()))
                })?;
                copy_tree_recursive(&resolved, &to, &skip_names)?;
                Ok(RepoFsResponse::Unit)
            }
            RepoFsRequest::FindExecutable(name) => {
                Ok(RepoFsResponse::OptPath(find_executable_in_path(&name)))
            }
        }
    }
}

fn find_executable_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn copy_tree_recursive(from: &Path, to: &Path, skip_names: &[String]) -> Result<(), RepoToolError> {
    fs::create_dir_all(to)
        .map_err(|e| RepoToolError::Io(format!("create_dir_all {}: {e}", to.display())))?;
    let mut entries: Vec<_> = fs::read_dir(from)
        .map_err(|e| RepoToolError::Io(format!("read_dir {}: {e}", from.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| RepoToolError::Io(e.to_string()))?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if skip_names.iter().any(|s| s == name_str.as_ref()) {
            continue;
        }
        let src = entry.path();
        let dst = to.join(&name);
        let ft = entry
            .file_type()
            .map_err(|e| RepoToolError::Io(format!("file_type {}: {e}", src.display())))?;
        if ft.is_symlink() {
            #[cfg(unix)]
            {
                let target = fs::read_link(&src)
                    .map_err(|e| RepoToolError::Io(format!("read_link {}: {e}", src.display())))?;
                std::os::unix::fs::symlink(&target, &dst)
                    .map_err(|e| RepoToolError::Io(format!("symlink {}: {e}", dst.display())))?;
            }
            #[cfg(not(unix))]
            {
                fs::copy(&src, &dst)
                    .map_err(|e| RepoToolError::Io(format!("copy {}: {e}", src.display())))?;
            }
        } else if ft.is_dir() {
            copy_tree_recursive(&src, &dst, skip_names)?;
        } else if ft.is_file() {
            fs::copy(&src, &dst)
                .map_err(|e| RepoToolError::Io(format!("copy {}: {e}", src.display())))?;
        }
    }
    Ok(())
}

fn walk_recursive(
    dir: &Path,
    skip_dirs: &[String],
    out: &mut Vec<PathBuf>,
) -> Result<(), RepoToolError> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| RepoToolError::Io(format!("read_dir {}: {e}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| RepoToolError::Io(e.to_string()))?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let ft = entry
            .file_type()
            .map_err(|e| RepoToolError::Io(format!("file_type {}: {e}", path.display())))?;
        if ft.is_dir() {
            if skip_dirs.iter().any(|s| s == name_str.as_ref()) {
                continue;
            }
            walk_recursive(&path, skip_dirs, out)?;
        } else if ft.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

/// Bounded subprocess request executed by `RepoProcessClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoProcRequest {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env_overrides: BTreeMap<String, String>,
    pub inherit_stdio: bool,
}

impl RepoProcRequest {
    pub fn captured(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            cwd: None,
            env_overrides: BTreeMap::new(),
            inherit_stdio: false,
        }
    }
}

/// Captured stdout/stderr/exit code from `RepoProcessClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoProcResponse {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl RepoProcResponse {
    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_str(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// Request sent to the browser QA driver `IoClient` port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QaDriverRequest {
    pub script: PathBuf,
    pub assets: PathBuf,
    pub agent: PathBuf,
    pub fixture: PathBuf,
    pub browser_output: PathBuf,
    pub env_overrides: BTreeMap<String, String>,
    pub timeout_secs: u64,
}

/// Allowlisted orchestration outcome from the browser QA driver port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QaDriverOutcome {
    Passed,
    DriverFailed,
    DriverDeadline,
    Interrupted,
    DriverKilledCleanupUnconfirmed,
}

impl QaDriverOutcome {
    pub fn failure_category(self) -> Option<&'static str> {
        match self {
            Self::Passed => None,
            Self::DriverFailed => Some("driver_failed"),
            Self::DriverDeadline => Some("driver_deadline"),
            Self::Interrupted => Some("interrupted"),
            Self::DriverKilledCleanupUnconfirmed => Some("driver_killed_cleanup_unconfirmed"),
        }
    }
}
