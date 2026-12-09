//! In-memory filesystem `IoClient` test double for `forge-clients::fs`.

use super::types::{valid_protected_report_path, FsConfig, FsError, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Default, Debug)]
struct MemoryFsState {
    files: BTreeMap<PathBuf, Vec<u8>>,
    protected_files: BTreeSet<PathBuf>,
    private_transfers: BTreeSet<PathBuf>,
    root_executables: BTreeSet<PathBuf>,
    protected_dirs: BTreeSet<PathBuf>,
    dirs: BTreeSet<PathBuf>,
    symlinks: BTreeMap<PathBuf, PathBuf>,
    executables: BTreeMap<String, PathBuf>,
    recorded: Vec<FsRequest>,
    next_temp_id: u64,
}

/// In-memory `FsRequest` `IoClient` double for deterministic testing without disk I/O.
#[derive(Clone, Default, Debug)]
pub struct MemoryFsClient {
    config: FsConfig,
    state: Arc<Mutex<MemoryFsState>>,
}

impl MemoryFsClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: FsConfig) -> Self {
        Self {
            config,
            state: Arc::new(Mutex::new(MemoryFsState::default())),
        }
    }

    pub fn config(&self) -> &FsConfig {
        &self.config
    }

    pub fn seed_file(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let path = path.into();
        let mut cur = path.parent();
        while let Some(dir) = cur {
            if dir.as_os_str().is_empty() {
                break;
            }
            st.dirs.insert(dir.to_path_buf());
            cur = dir.parent();
        }
        st.root_executables.remove(&path);
        st.files.insert(path, bytes.into());
    }

    /// Seed an existing directory chain the protected publication boundary accepts.
    pub fn seed_protected_dir(&self, path: impl Into<PathBuf>) {
        let path = path.into();
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut current = Some(path.as_path());
        while let Some(dir) = current {
            if dir.as_os_str().is_empty() {
                break;
            }
            st.protected_dirs.insert(dir.to_path_buf());
            st.dirs.insert(dir.to_path_buf());
            current = dir.parent();
        }
    }

    /// Seed bytes the caller may acquire through the root-owned read boundary.
    pub fn seed_root_owned_file(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        let path = path.into();
        self.seed_file(path.clone(), bytes);
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .protected_files
            .insert(path);
    }

    pub fn seed_root_owned_executable(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        let path = path.into();
        self.seed_root_owned_file(&path, bytes);
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .root_executables
            .insert(path);
    }

    pub fn seed_dir(&self, path: impl Into<PathBuf>) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .dirs
            .insert(path.into());
    }

    pub fn seed_executable(&self, name: impl Into<String>, path: impl Into<PathBuf>) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let path = path.into();
        st.files.entry(path.clone()).or_default();
        st.executables.insert(name.into(), path);
    }

    pub fn recorded_requests(&self) -> Vec<FsRequest> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded
            .clone()
    }
}

impl IoClient for MemoryFsClient {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let request = self.config.scope_request(request)?;
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        self.config
            .check_request_symlinks(&request, |p| st.symlinks.contains_key(p))?;
        st.recorded.push(request.clone());
        match request {
            FsRequest::ReadBytes(path) => st
                .files
                .get(&path)
                .cloned()
                .map(FsResponse::Bytes)
                .ok_or_else(|| FsError::NotFound(path.display().to_string())),
            FsRequest::ReadPrivateTransfer {
                path,
                expected_bytes,
            } => st
                .files
                .get(&path)
                .filter(|bytes| {
                    expected_bytes > 0
                        && bytes.len() == expected_bytes
                        && st.private_transfers.contains(&path)
                        && !path.ancestors().any(|p| st.symlinks.contains_key(p))
                })
                .cloned()
                .map(FsResponse::Bytes)
                .ok_or_else(|| FsError::Io("unsafe or incomplete private file".into())),
            FsRequest::ReplacePrivateTransfer { path, bytes } => {
                if !valid_protected_report_path(&path)
                    || !path.parent().is_some_and(|p| {
                        st.dirs.contains(p) && !p.ancestors().any(|a| st.symlinks.contains_key(a))
                    })
                {
                    return Err(FsError::Io("unsafe private transfer directory".into()));
                }
                st.symlinks.remove(&path);
                st.protected_files.remove(&path);
                st.root_executables.remove(&path);
                st.private_transfers.insert(path.clone());
                st.files.insert(path, bytes);
                Ok(FsResponse::Unit)
            }
            FsRequest::ReadRootOwnedFile { path, max_bytes }
            | FsRequest::ReadConfirmedProtectedReport { path, max_bytes } => st
                .files
                .get(&path)
                .filter(|bytes| {
                    bytes.len() <= max_bytes
                        && st.protected_files.contains(&path)
                        && !st.symlinks.contains_key(&path)
                })
                .cloned()
                .map(FsResponse::Bytes)
                .ok_or_else(|| FsError::Io("expected a protected root-owned file".into())),
            FsRequest::ReadRootOwnedExecutable { path, max_bytes } => st
                .files
                .get(&path)
                .filter(|bytes| {
                    bytes.len() <= max_bytes
                        && st.protected_files.contains(&path)
                        && st.root_executables.contains(&path)
                        && !st.symlinks.contains_key(&path)
                })
                .cloned()
                .map(FsResponse::Bytes)
                .ok_or_else(|| FsError::Io("expected a root-owned 0755 executable".into())),
            FsRequest::ConfirmDirectoryPublication(path) => {
                if st.dirs.contains(&path) && !st.symlinks.keys().any(|p| p.starts_with(&path)) {
                    Ok(FsResponse::Unit)
                } else {
                    Err(FsError::Io("cannot confirm published directory".into()))
                }
            }
            FsRequest::CreateProtectedStaging { parent } => {
                if !st.protected_dirs.contains(&parent) {
                    return Err(FsError::Io("expected protected staging parent".into()));
                }
                st.next_temp_id += 1;
                let path = parent.join(format!("forge-runtime-stage-{}", st.next_temp_id));
                st.dirs.insert(path.clone());
                st.protected_dirs.insert(path.clone());
                Ok(FsResponse::Path(path))
            }
            FsRequest::PublishProtectedReport {
                path,
                bytes,
                max_bytes,
            } => publish_protected_report(&mut st, path, bytes, max_bytes),
            FsRequest::WriteBytes { path, bytes } => {
                let mut cur = path.parent();
                while let Some(parent) = cur {
                    if parent.as_os_str().is_empty() {
                        break;
                    }
                    st.dirs.insert(parent.to_path_buf());
                    cur = parent.parent();
                }
                st.files.insert(path, bytes);
                Ok(FsResponse::Unit)
            }
            FsRequest::AppendBytes { path, bytes } => {
                let mut cur = path.parent();
                while let Some(parent) = cur {
                    if parent.as_os_str().is_empty() {
                        break;
                    }
                    st.dirs.insert(parent.to_path_buf());
                    cur = parent.parent();
                }
                st.files.entry(path).or_default().extend(bytes);
                Ok(FsResponse::Unit)
            }
            FsRequest::CopyFile { from, to } => {
                let bytes = st
                    .files
                    .get(&from)
                    .cloned()
                    .ok_or_else(|| FsError::NotFound(from.display().to_string()))?;
                st.files.insert(to, bytes);
                Ok(FsResponse::Unit)
            }
            FsRequest::PublishDirectory { from, to } => publish_directory(&mut st, from, to),
            FsRequest::Rename { from, to } => {
                let bytes = st
                    .files
                    .remove(&from)
                    .ok_or_else(|| FsError::NotFound(from.display().to_string()))?;
                let mut cur = to.parent();
                while let Some(parent) = cur {
                    if parent.as_os_str().is_empty() {
                        break;
                    }
                    st.dirs.insert(parent.to_path_buf());
                    cur = parent.parent();
                }
                st.files.insert(to, bytes);
                Ok(FsResponse::Unit)
            }
            FsRequest::CreateDirAll(path) => {
                let mut cur = Some(path.as_path());
                while let Some(dir) = cur {
                    if dir.as_os_str().is_empty() {
                        break;
                    }
                    st.dirs.insert(dir.to_path_buf());
                    cur = dir.parent();
                }
                Ok(FsResponse::Unit)
            }
            FsRequest::RemoveFile(path) => {
                if st.dirs.contains(&path) {
                    return Err(FsError::Io(format!(
                        "remove_file {}: is a directory",
                        path.display()
                    )));
                }
                st.files.remove(&path);
                st.symlinks.remove(&path);
                st.root_executables.remove(&path);
                st.protected_files.remove(&path);
                Ok(FsResponse::Unit)
            }
            FsRequest::RemoveDir(path) | FsRequest::RemoveDirAll(path) => {
                st.dirs.remove(&path);
                st.files.retain(|p, _| !p.starts_with(&path));
                st.root_executables.retain(|p| !p.starts_with(&path));
                st.protected_files.retain(|p| !p.starts_with(&path));
                st.protected_dirs
                    .retain(|dir| dir != &path && !dir.starts_with(&path));
                Ok(FsResponse::Unit)
            }
            FsRequest::IsFile(path) => Ok(FsResponse::Bool(st.files.contains_key(&path))),
            FsRequest::IsDir(path) => {
                let is_dir =
                    st.dirs.contains(&path) || st.files.keys().any(|p| p.starts_with(&path));
                Ok(FsResponse::Bool(is_dir))
            }
            FsRequest::IsSymlink(path) => Ok(FsResponse::Bool(st.symlinks.contains_key(&path))),
            FsRequest::Exists(path) => Ok(FsResponse::Bool(
                st.files.contains_key(&path)
                    || st.dirs.contains(&path)
                    || st.symlinks.contains_key(&path),
            )),
            FsRequest::ReadLink(path) => st
                .symlinks
                .get(&path)
                .cloned()
                .map(FsResponse::Path)
                .ok_or_else(|| FsError::NotFound(path.display().to_string())),
            FsRequest::SymlinkDir { target, link } => {
                st.symlinks.insert(link, target);
                Ok(FsResponse::Unit)
            }
            FsRequest::FileLen(path) => st
                .files
                .get(&path)
                .map(|b| FsResponse::Len(b.len() as u64))
                .ok_or_else(|| FsError::NotFound(path.display().to_string())),
            FsRequest::ListDir(dir) => {
                let mut entries: Vec<String> = st
                    .files
                    .keys()
                    .chain(st.dirs.iter())
                    .filter_map(|p| {
                        if p.parent() == Some(dir.as_path()) {
                            p.file_name().and_then(|n| n.to_str()).map(str::to_string)
                        } else {
                            None
                        }
                    })
                    .collect();
                entries.sort();
                entries.dedup();
                Ok(FsResponse::Entries(entries))
            }
            FsRequest::WalkFiles { root, skip_dirs } => {
                let mut paths: Vec<PathBuf> = st
                    .files
                    .keys()
                    .filter(|p| {
                        p.starts_with(&root)
                            && !p.strip_prefix(&root).is_ok_and(|rel| {
                                rel.components().any(|c| {
                                    c.as_os_str()
                                        .to_str()
                                        .is_some_and(|s| skip_dirs.iter().any(|k| k == s))
                                })
                            })
                    })
                    .cloned()
                    .collect();
                paths.sort();
                Ok(FsResponse::Paths(paths))
            }
            FsRequest::CreateTempDir { parent, prefix } => {
                st.next_temp_id += 1;
                let base = parent.unwrap_or_else(|| PathBuf::from("/mem/tmp"));
                let dir = base.join(format!("{prefix}-{}", st.next_temp_id));
                st.dirs.insert(dir.clone());
                Ok(FsResponse::Path(dir))
            }
            FsRequest::CopyTreeFollowRoot {
                from,
                to,
                skip_names,
            } => {
                let entries: Vec<(PathBuf, Vec<u8>)> = st
                    .files
                    .iter()
                    .filter_map(|(path, bytes)| {
                        let rel = path.strip_prefix(&from).ok()?;
                        if rel.components().any(|c| {
                            c.as_os_str()
                                .to_str()
                                .is_some_and(|s| skip_names.iter().any(|k| k == s))
                        }) {
                            return None;
                        }
                        Some((to.join(rel), bytes.clone()))
                    })
                    .collect();
                if self.config.root.is_some() {
                    self.config
                        .check_path_symlinks(&to, true, |p| st.symlinks.contains_key(p))?;
                    for (dst, _) in &entries {
                        self.config
                            .check_path_symlinks(dst, true, |p| st.symlinks.contains_key(p))?;
                    }
                }
                st.dirs.insert(to);
                for (dst, bytes) in entries {
                    st.files.insert(dst, bytes);
                }
                Ok(FsResponse::Unit)
            }
            FsRequest::FindExecutable(name) => {
                Ok(FsResponse::OptPath(st.executables.get(&name).cloned()))
            }
        }
    }
}

/// Move one complete directory without overwriting an existing name.
fn publish_directory(
    st: &mut MemoryFsState,
    from: PathBuf,
    to: PathBuf,
) -> Result<FsResponse, FsError> {
    if !super::publish_directory::siblings(&from, &to)
        || !st.dirs.contains(&from)
        || st.dirs.contains(&to)
        || st.files.contains_key(&to)
        || st.symlinks.contains_key(&to)
        || st.symlinks.keys().any(|p| p.starts_with(&from))
    {
        return Err(FsError::Io(
            "invalid immutable directory publication".into(),
        ));
    }
    let relocated =
        |path: &PathBuf| to.join(path.strip_prefix(&from).expect("selected descendant"));
    let paths: Vec<_> = st
        .files
        .keys()
        .filter(|p| p.starts_with(&from))
        .cloned()
        .collect();
    for p in paths {
        let bytes = st.files.remove(&p).expect("selected file");
        let new = relocated(&p);
        if st.root_executables.remove(&p) {
            st.root_executables.insert(new.clone());
        }
        if st.protected_files.remove(&p) {
            st.protected_files.insert(new.clone());
        }
        st.files.insert(new, bytes);
    }
    let paths: Vec<_> = st
        .dirs
        .iter()
        .filter(|p| p.starts_with(&from))
        .cloned()
        .collect();
    for p in paths {
        let new = relocated(&p);
        st.dirs.remove(&p);
        st.dirs.insert(new.clone());
        if st.protected_dirs.remove(&p) {
            st.protected_dirs.insert(new);
        }
    }
    Ok(FsResponse::Unit)
}

fn publish_protected_report(
    st: &mut MemoryFsState,
    path: PathBuf,
    bytes: Vec<u8>,
    max_bytes: usize,
) -> Result<FsResponse, FsError> {
    let refusal = || FsError::Io("expected a protected root-owned file".into());
    if !valid_protected_report_path(&path) {
        return Err(refusal());
    }
    let ancestors: Vec<PathBuf> = path.ancestors().skip(1).map(PathBuf::from).collect();
    for parent in ancestors.into_iter().rev() {
        if st.symlinks.contains_key(&parent) {
            return Err(refusal());
        }
        if st.protected_dirs.contains(&parent) {
            continue;
        }
        if st.dirs.contains(&parent) || st.files.contains_key(&parent) {
            return Err(refusal());
        }
        return Err(FsError::NotFound(parent.display().to_string()));
    }
    if st.files.contains_key(&path) || st.symlinks.contains_key(&path) || st.dirs.contains(&path) {
        return Err(FsError::Io("protected report already exists".into()));
    }
    if bytes.len() > max_bytes {
        return Err(refusal());
    }
    st.protected_files.insert(path.clone());
    st.files.insert(path, bytes);
    Ok(FsResponse::Unit)
}
