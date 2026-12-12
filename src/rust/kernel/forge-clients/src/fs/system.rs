//! Production host OS filesystem `IoClient` for `forge-clients::fs`.

use super::types::{FsConfig, FsError, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Host OS filesystem `IoClient`.
#[derive(Clone, Debug, Default)]
pub struct SystemFsClient {
    config: FsConfig,
}

impl SystemFsClient {
    pub fn new(config: FsConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &FsConfig {
        &self.config
    }
}

impl IoClient for SystemFsClient {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let request = self.config.scope_request(request)?;
        self.config.check_request_symlinks(&request, |p| {
            fs::symlink_metadata(p)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
        })?;
        match request {
            FsRequest::ReadBytes(path) => match fs::read(&path) {
                Ok(bytes) => Ok(FsResponse::Bytes(bytes)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    Err(FsError::NotFound(path.display().to_string()))
                }
                Err(err) => Err(FsError::Io(format!("read {}: {err}", path.display()))),
            },
            FsRequest::ReadPrivateTransfer {
                path,
                expected_bytes,
            } => super::private_transfer::read(&path, expected_bytes).map(FsResponse::Bytes),
            FsRequest::ReplacePrivateTransfer { path, bytes } => {
                super::private_transfer::replace(&path, &bytes).map(|()| FsResponse::Unit)
            }
            FsRequest::ReadRootOwnedFile { path, max_bytes } => {
                read_root_owned_file(&path, max_bytes, false, false).map(FsResponse::Bytes)
            }
            FsRequest::ReadConfirmedProtectedReport { path, max_bytes } => {
                read_root_owned_file(&path, max_bytes, false, true).map(FsResponse::Bytes)
            }
            FsRequest::ReadRootOwnedExecutable { path, max_bytes } => {
                read_root_owned_file(&path, max_bytes, true, false).map(FsResponse::Bytes)
            }
            FsRequest::ConfirmDirectoryPublication(path) => {
                super::publish_directory::confirm(&path).map(|()| FsResponse::Unit)
            }
            FsRequest::CreateProtectedStaging { parent } => {
                create_protected_staging(&parent).map(FsResponse::Path)
            }
            FsRequest::PublishProtectedReport {
                path,
                bytes,
                max_bytes,
            } => publish_protected_report(&path, &bytes, max_bytes).map(|()| FsResponse::Unit),
            FsRequest::WriteBytes { path, bytes } => {
                ensure_parent(&path)?;
                fs::write(&path, bytes)
                    .map(|()| FsResponse::Unit)
                    .map_err(|err| FsError::Io(format!("write {}: {err}", path.display())))
            }
            FsRequest::AppendBytes { path, bytes } => {
                ensure_parent(&path)?;
                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(|err| FsError::Io(format!("open append {}: {err}", path.display())))?;
                file.write_all(&bytes)
                    .map(|()| FsResponse::Unit)
                    .map_err(|err| FsError::Io(format!("append {}: {err}", path.display())))
            }
            FsRequest::CopyFile { from, to } => {
                ensure_parent(&to)?;
                fs::copy(&from, &to)
                    .map(|_| FsResponse::Unit)
                    .map_err(|err| {
                        FsError::Io(format!(
                            "copy {} -> {}: {err}",
                            from.display(),
                            to.display()
                        ))
                    })
            }
            FsRequest::PublishDirectory { from, to } => {
                super::publish_directory::publish(&from, &to)?;
                Ok(FsResponse::Unit)
            }
            FsRequest::Rename { from, to } => {
                ensure_parent(&to)?;
                fs::rename(&from, &to)
                    .map(|()| FsResponse::Unit)
                    .map_err(|err| {
                        FsError::Io(format!(
                            "rename {} -> {}: {err}",
                            from.display(),
                            to.display()
                        ))
                    })
            }
            FsRequest::CreateDirAll(path) => fs::create_dir_all(&path)
                .map(|()| FsResponse::Unit)
                .map_err(|err| FsError::Io(format!("create_dir_all {}: {err}", path.display()))),
            FsRequest::RemoveFile(path) => match fs::remove_file(&path) {
                Ok(()) => Ok(FsResponse::Unit),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(FsResponse::Unit),
                Err(err) => Err(FsError::Io(format!(
                    "remove_file {}: {err}",
                    path.display()
                ))),
            },
            FsRequest::RemoveDir(path) => fs::remove_dir(&path)
                .map(|()| FsResponse::Unit)
                .map_err(|err| FsError::Io(format!("remove_dir {}: {err}", path.display()))),
            FsRequest::RemoveDirAll(path) => match fs::remove_dir_all(&path) {
                Ok(()) => Ok(FsResponse::Unit),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(FsResponse::Unit),
                Err(err) => Err(FsError::Io(format!(
                    "remove_dir_all {}: {err}",
                    path.display()
                ))),
            },
            FsRequest::IsFile(path) => Ok(FsResponse::Bool(path.is_file())),
            FsRequest::IsDir(path) => Ok(FsResponse::Bool(path.is_dir())),
            FsRequest::IsSymlink(path) => Ok(FsResponse::Bool(
                fs::symlink_metadata(&path)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false),
            )),
            FsRequest::Exists(path) => Ok(FsResponse::Bool(path.exists())),
            FsRequest::ReadLink(path) => fs::read_link(&path)
                .map(FsResponse::Path)
                .map_err(|err| FsError::Io(format!("read_link {}: {err}", path.display()))),
            FsRequest::SymlinkDir { target, link } => {
                ensure_parent(&link)?;
                symlink_dir_impl(&target, &link)
                    .map(|()| FsResponse::Unit)
                    .map_err(|err| {
                        FsError::Io(format!(
                            "symlink_dir {} -> {}: {err}",
                            target.display(),
                            link.display()
                        ))
                    })
            }
            FsRequest::FileLen(path) => fs::metadata(&path)
                .map(|m| FsResponse::Len(m.len()))
                .map_err(|err| FsError::Io(format!("metadata {}: {err}", path.display()))),
            FsRequest::ListDir(path) => {
                let mut entries = Vec::new();
                let rd = fs::read_dir(&path)
                    .map_err(|err| FsError::Io(format!("read_dir {}: {err}", path.display())))?;
                for item in rd {
                    let entry = item.map_err(|err| FsError::Io(err.to_string()))?;
                    entries.push(entry.file_name().to_string_lossy().into_owned());
                }
                entries.sort();
                Ok(FsResponse::Entries(entries))
            }
            FsRequest::WalkFiles { root, skip_dirs } => {
                let mut paths = Vec::new();
                walk_files_rec(&root, &skip_dirs, &mut paths)?;
                paths.sort();
                Ok(FsResponse::Paths(paths))
            }
            FsRequest::CreateTempDir { parent, prefix } => {
                let base = parent.unwrap_or_else(std::env::temp_dir);
                fs::create_dir_all(&base)
                    .map_err(|err| FsError::Io(format!("mkdir {}: {err}", base.display())))?;
                for _ in 0..32 {
                    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
                    let candidate = base.join(format!("{prefix}-{}-{seq}", std::process::id()));
                    match fs::create_dir(&candidate) {
                        Ok(()) => return Ok(FsResponse::Path(candidate)),
                        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(err) => {
                            return Err(FsError::Io(format!(
                                "create_dir {}: {err}",
                                candidate.display()
                            )))
                        }
                    }
                }
                Err(FsError::Io("exhausted unique temp dir attempts".into()))
            }
            FsRequest::CopyTreeFollowRoot {
                from,
                to,
                skip_names,
            } => {
                copy_tree_impl(&from, &to, &skip_names, self.config.root.as_deref())?;
                Ok(FsResponse::Unit)
            }
            FsRequest::FindExecutable(name) => {
                if name.trim().is_empty() {
                    return Ok(FsResponse::OptPath(None));
                }
                let candidate = Path::new(&name);
                if candidate.components().count() > 1 {
                    return Ok(FsResponse::OptPath(
                        is_executable(candidate).then(|| candidate.to_path_buf()),
                    ));
                }
                let found = std::env::var_os("PATH").and_then(|paths| {
                    std::env::split_paths(&paths)
                        .map(|dir| dir.join(&name))
                        .find(|p| is_executable(p))
                });
                Ok(FsResponse::OptPath(found))
            }
        }
    }
}

fn unsafe_protected_file() -> FsError {
    FsError::Io("expected a protected root-owned file".into())
}

#[cfg(unix)]
fn protected_metadata(path: &Path) -> Result<fs::Metadata, FsError> {
    fs::symlink_metadata(path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound(path.display().to_string()),
        _ => FsError::Io(format!("protected metadata {}: {err}", path.display())),
    })
}

/// Directories above a protected file: absolute, no `..`, and each existing
/// directory is root-owned and not group or world writable. Symlinks fail
/// `is_dir` on `symlink_metadata`, so they are refused.
#[cfg(unix)]
fn ensure_protected_directory_chain(path: &Path) -> Result<(), FsError> {
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(unsafe_protected_file());
    }
    let root_owned = |metadata: &fs::Metadata| metadata.uid() == 0 && metadata.mode() & 0o022 == 0;
    let ancestors: Vec<_> = path.ancestors().skip(1).collect();
    for parent in ancestors.into_iter().rev() {
        let metadata = protected_metadata(parent)?;
        if !metadata.is_dir() || !root_owned(&metadata) {
            return Err(unsafe_protected_file());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn create_protected_staging(parent: &Path) -> Result<PathBuf, FsError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    ensure_protected_directory_chain(&parent.join("stage"))?;
    for _ in 0..32 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("forge-runtime-stage-{}-{seq}", std::process::id()));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                    .map_err(|e| FsError::Io(format!("set release directory permissions: {e}")))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(FsError::Io(format!("create protected staging: {e}"))),
        }
    }
    Err(FsError::Io("protected staging names exhausted".into()))
}
#[cfg(not(unix))]
fn create_protected_staging(_: &Path) -> Result<PathBuf, FsError> {
    Err(unsafe_protected_file())
}

#[cfg(unix)]
fn read_root_owned_file(
    path: &Path,
    max_bytes: usize,
    executable: bool,
    confirm: bool,
) -> Result<Vec<u8>, FsError> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;

    let identity = |metadata: &fs::Metadata| {
        (
            metadata.dev(),
            metadata.ino(),
            metadata.len(),
            metadata.uid(),
            metadata.gid(),
            metadata.mode(),
            metadata.nlink(),
            metadata.ctime(),
            metadata.ctime_nsec(),
            metadata.mtime(),
            metadata.mtime_nsec(),
        )
    };
    ensure_protected_directory_chain(path)?;

    let named = protected_metadata(path)?;
    if !named.is_file()
        || named.uid() != 0
        || named.mode() & 0o022 != 0
        || (executable && (named.gid() != 0 || named.mode() & 0o7777 != 0o755))
        || named.nlink() != 1
        || named.len() > max_bytes as u64
    {
        return Err(unsafe_protected_file());
    }
    let file = fs::File::open(path).map_err(|err| FsError::Io(format!("protected open: {err}")))?;
    let before = file.metadata().map_err(|_| unsafe_protected_file())?;
    if identity(&before) != identity(&named) {
        return Err(unsafe_protected_file());
    }
    let mut bytes = Vec::new();
    (&file)
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| FsError::Io(format!("protected read: {err}")))?;
    if confirm {
        file.sync_all()
            .and_then(|()| fs::File::open(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?))
            .and_then(|parent| parent.sync_all())
            .map_err(|err| FsError::Io(format!("confirm protected report durability: {err}")))?;
    }
    if bytes.len() > max_bytes
        || bytes.len() as u64 != before.len()
        || identity(&file.metadata().map_err(|_| unsafe_protected_file())?) != identity(&before)
        || identity(&protected_metadata(path)?) != identity(&before)
    {
        return Err(unsafe_protected_file());
    }
    Ok(bytes)
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn publish_protected_report(path: &Path, bytes: &[u8], max_bytes: usize) -> Result<(), FsError> {
    use nix::errno::Errno;
    use nix::fcntl::{renameat2, RenameFlags};
    use std::io::ErrorKind;
    if !super::types::valid_protected_report_path(path) {
        return Err(unsafe_protected_file());
    }
    ensure_protected_directory_chain(path)?;
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(FsError::Io("protected report already exists".into())),
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(FsError::Io(format!(
                "protected publish {}: {err}",
                path.display()
            )))
        }
    }
    if bytes.len() > max_bytes {
        return Err(unsafe_protected_file());
    }
    let parent = path.parent().ok_or_else(unsafe_protected_file)?;
    let directory = fs::File::open(parent).map_err(|error| {
        FsError::Io(format!(
            "protected report directory {}: {error}",
            parent.display()
        ))
    })?;
    let (mut file, temp_path) = create_private_temp(parent)?;
    let temp = PrivateTemp(temp_path);
    write_private_temp(&mut file, &temp.0, bytes)?;
    // The final inode has one name even if this process stops after publication.
    match renameat2(
        &directory,
        temp.0.file_name().ok_or_else(unsafe_protected_file)?,
        &directory,
        path.file_name().ok_or_else(unsafe_protected_file)?,
        RenameFlags::RENAME_NOREPLACE,
    ) {
        Ok(()) => directory.sync_all().map_err(|error| {
            FsError::Io(format!(
                "protected report directory sync {}: {error}",
                parent.display()
            ))
        }),
        Err(Errno::EEXIST) => Err(FsError::Io("protected report already exists".into())),
        Err(err) => Err(FsError::Io(format!(
            "protected publish {}: {err}",
            path.display()
        ))),
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn create_private_temp(parent: &Path) -> Result<(fs::File, PathBuf), FsError> {
    use std::io::ErrorKind;
    use std::os::unix::fs::OpenOptionsExt;

    for _ in 0..32 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".forge-protected-report-{}-{}",
            std::process::id(),
            seq
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(file) => return Ok((file, candidate)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(FsError::Io(format!(
                    "protected temp {}: {err}",
                    candidate.display()
                )))
            }
        }
    }
    Err(FsError::Io("exhausted private report temp attempts".into()))
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn write_private_temp(file: &mut fs::File, path: &Path, bytes: &[u8]) -> Result<(), FsError> {
    file.write_all(bytes)
        .map_err(|err| FsError::Io(format!("protected temp write {}: {err}", path.display())))?;
    file.sync_all()
        .map_err(|err| FsError::Io(format!("protected temp sync {}: {err}", path.display())))?;
    Ok(())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
struct PrivateTemp(PathBuf);

#[cfg(all(target_os = "linux", target_env = "gnu"))]
impl Drop for PrivateTemp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(not(unix))]
fn read_root_owned_file(
    _path: &Path,
    _max_bytes: usize,
    _executable: bool,
    _confirm: bool,
) -> Result<Vec<u8>, FsError> {
    Err(FsError::Io(
        "protected file reads require Unix metadata".into(),
    ))
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn publish_protected_report(_path: &Path, _bytes: &[u8], _max_bytes: usize) -> Result<(), FsError> {
    Err(FsError::Io(
        "protected report publication requires Linux GNU no-replace rename".into(),
    ))
}

fn ensure_parent(path: &Path) -> Result<(), FsError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                FsError::Io(format!("create_dir_all {}: {err}", parent.display()))
            })?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn symlink_dir_impl(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink_dir_impl(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "directory symlinks require unix",
    ))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn walk_files_rec(dir: &Path, skip_dirs: &[String], out: &mut Vec<PathBuf>) -> Result<(), FsError> {
    if !dir.is_dir() {
        return Ok(());
    }
    let rd = fs::read_dir(dir)
        .map_err(|err| FsError::Io(format!("read_dir {}: {err}", dir.display())))?;
    for item in rd {
        let entry = item.map_err(|err| FsError::Io(err.to_string()))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ft = entry
            .file_type()
            .map_err(|err| FsError::Io(err.to_string()))?;
        if ft.is_dir() {
            if skip_dirs.iter().any(|s| s == &name) {
                continue;
            }
            walk_files_rec(&path, skip_dirs, out)?;
        } else if ft.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn refuse_if_rooted_symlink(path: &Path, root: &Path) -> Result<(), FsError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(FsError::Io(format!(
            "refusing symlink traversal at {} under fs.root {}",
            path.display(),
            root.display()
        ))),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(FsError::Io(format!(
            "symlink_metadata {}: {err}",
            path.display()
        ))),
    }
}

fn ensure_copy_tree_dir(to: &Path, rooted: Option<&Path>) -> Result<(), FsError> {
    let Some(root) = rooted else {
        return fs::create_dir_all(to)
            .map_err(|err| FsError::Io(format!("create_dir_all {}: {err}", to.display())));
    };
    refuse_if_rooted_symlink(root, root)?;
    let rel = to.strip_prefix(root).map_err(|_| {
        FsError::Configuration(format!(
            "path {} escapes configured fs.root {}",
            to.display(),
            root.display()
        ))
    })?;
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        refuse_if_rooted_symlink(&cur, root)?;
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_dir() => {}
            Ok(_) => {
                return Err(FsError::Io(format!(
                    "copy_tree destination {} exists and is not a directory",
                    cur.display()
                )));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&cur)
                    .map_err(|err| FsError::Io(format!("create_dir {}: {err}", cur.display())))?;
            }
            Err(err) => {
                return Err(FsError::Io(format!(
                    "symlink_metadata {}: {err}",
                    cur.display()
                )));
            }
        }
    }
    Ok(())
}

fn copy_tree_file(src_path: &Path, dst_path: &Path, rooted: Option<&Path>) -> Result<(), FsError> {
    let Some(root) = rooted else {
        fs::copy(src_path, dst_path).map_err(|err| {
            FsError::Io(format!(
                "copy {} -> {}: {err}",
                src_path.display(),
                dst_path.display()
            ))
        })?;
        return Ok(());
    };
    refuse_if_rooted_symlink(dst_path, root)?;
    #[cfg(unix)]
    {
        use nix::fcntl::{open, OFlag};
        use nix::sys::stat::Mode;
        let mut src = fs::File::open(src_path).map_err(|err| {
            FsError::Io(format!(
                "copy {} -> {}: {err}",
                src_path.display(),
                dst_path.display()
            ))
        })?;
        let fd = open(
            dst_path,
            OFlag::O_WRONLY
                | OFlag::O_CREAT
                | OFlag::O_TRUNC
                | OFlag::O_NOFOLLOW
                | OFlag::O_CLOEXEC,
            Mode::from_bits_truncate(0o666),
        )
        .map_err(|err| {
            FsError::Io(format!(
                "copy {} -> {}: {err}",
                src_path.display(),
                dst_path.display()
            ))
        })?;
        let mut dst = fs::File::from(fd);
        std::io::copy(&mut src, &mut dst).map_err(|err| {
            FsError::Io(format!(
                "copy {} -> {}: {err}",
                src_path.display(),
                dst_path.display()
            ))
        })?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        fs::copy(src_path, dst_path).map_err(|err| {
            FsError::Io(format!(
                "copy {} -> {}: {err}",
                src_path.display(),
                dst_path.display()
            ))
        })?;
        Ok(())
    }
}

fn copy_tree_impl(
    from: &Path,
    to: &Path,
    skip_names: &[String],
    rooted: Option<&Path>,
) -> Result<(), FsError> {
    ensure_copy_tree_dir(to, rooted)?;
    let rd = fs::read_dir(from)
        .map_err(|err| FsError::Io(format!("read_dir {}: {err}", from.display())))?;
    for item in rd {
        let entry = item.map_err(|err| FsError::Io(err.to_string()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip_names.iter().any(|s| s == &name) {
            continue;
        }
        let src_path = entry.path();
        let dst_path = to.join(&name);
        let ft = entry
            .file_type()
            .map_err(|err| FsError::Io(err.to_string()))?;
        if ft.is_dir() {
            copy_tree_impl(&src_path, &dst_path, skip_names, rooted)?;
        } else if ft.is_file() {
            copy_tree_file(&src_path, &dst_path, rooted)?;
        }
    }
    Ok(())
}
