//! Driven `IoClient` ports and native filesystem adapter for `forge-repo-tools`.

use crate::error::RepoToolError;
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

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
    ListDir(PathBuf),
    WalkFiles {
        root: PathBuf,
        skip_dirs: Vec<String>,
    },
}

/// Typed responses from the `forge-repo-tools` filesystem `IoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoFsResponse {
    Bytes(Vec<u8>),
    Bool(bool),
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
        }
    }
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
