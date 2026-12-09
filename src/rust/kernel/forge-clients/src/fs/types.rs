//! Pure filesystem request, response, configuration, and error contracts for `forge-clients::fs`.

use std::error::Error;
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Binding identifier published when the `fs` client is enabled in `FacadeConfig`.
pub const FS_BINDING: &str = "forge.clients.fs";

pub(super) fn valid_protected_report_path(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && !path
            .components()
            .any(|component| component == Component::ParentDir)
        && !path
            .as_os_str()
            .as_encoded_bytes()
            .split(|byte| *byte == b'/' || *byte == std::path::MAIN_SEPARATOR as u8)
            .any(|segment| segment == b".")
}

/// Boot-time configuration for [`super::system::SystemFsClient`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FsConfig {
    pub root: Option<PathBuf>,
}

impl FsConfig {
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: Some(root.into()),
        }
    }

    /// Pure configuration validation without filesystem I/O.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(root) = &self.root {
            if !root.is_absolute()
                || root.as_os_str().is_empty()
                || root.to_string_lossy().contains('\0')
                || root
                    .components()
                    .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
            {
                return Err(format!(
                    "fs.root {:?} must be a normalized absolute path without parent segments",
                    root
                ));
            }
        }
        Ok(())
    }

    /// Resolve `candidate` inside `self.root` when a root jail is configured.
    pub fn resolve_path(&self, candidate: &Path) -> Result<PathBuf, FsError> {
        let Some(root) = &self.root else {
            return Ok(candidate.to_path_buf());
        };
        self.validate().map_err(FsError::Configuration)?;
        if candidate.as_os_str().is_empty() || candidate.to_string_lossy().contains('\0') {
            return Err(FsError::Configuration(
                "filesystem path must not be empty or contain NUL".into(),
            ));
        }
        if candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(FsError::Configuration(format!(
                "path {} contains parent traversal outside fs.root {}",
                candidate.display(),
                root.display()
            )));
        }
        if candidate.is_absolute() {
            let mut normalized = PathBuf::new();
            for comp in candidate.components() {
                match comp {
                    Component::RootDir => normalized.push(comp.as_os_str()),
                    Component::Normal(seg) => normalized.push(seg),
                    Component::CurDir => {}
                    Component::ParentDir | Component::Prefix(_) => unreachable!(),
                }
            }
            if !normalized.starts_with(root) {
                return Err(FsError::Configuration(format!(
                    "path {} escapes configured fs.root {}",
                    candidate.display(),
                    root.display()
                )));
            }
            Ok(normalized)
        } else {
            let mut out = root.clone();
            for comp in candidate.components() {
                if let Component::Normal(seg) = comp {
                    out.push(seg);
                }
            }
            Ok(out)
        }
    }

    /// Rewrite every path in `request` under `self.root` when configured.
    pub(super) fn scope_request(&self, request: FsRequest) -> Result<FsRequest, FsError> {
        let Some(root) = &self.root else {
            return Ok(request);
        };
        self.validate().map_err(FsError::Configuration)?;
        match request {
            FsRequest::ReadBytes(p) => Ok(FsRequest::ReadBytes(self.resolve_path(&p)?)),
            FsRequest::ReadPrivateTransfer {
                path,
                expected_bytes,
            } => Ok(FsRequest::ReadPrivateTransfer {
                path: self.resolve_path(&path)?,
                expected_bytes,
            }),
            FsRequest::ReplacePrivateTransfer { path, bytes } => {
                Ok(FsRequest::ReplacePrivateTransfer {
                    path: self.resolve_path(&path)?,
                    bytes,
                })
            }
            FsRequest::ReadRootOwnedFile { path, max_bytes } => Ok(FsRequest::ReadRootOwnedFile {
                path: self.resolve_path(&path)?,
                max_bytes,
            }),
            FsRequest::ReadConfirmedProtectedReport { path, max_bytes } => {
                Ok(FsRequest::ReadConfirmedProtectedReport {
                    path: self.resolve_path(&path)?,
                    max_bytes,
                })
            }
            FsRequest::ReadRootOwnedExecutable { path, max_bytes } => {
                Ok(FsRequest::ReadRootOwnedExecutable {
                    path: self.resolve_path(&path)?,
                    max_bytes,
                })
            }
            FsRequest::ConfirmDirectoryPublication(p) => Ok(
                FsRequest::ConfirmDirectoryPublication(self.resolve_path(&p)?),
            ),
            FsRequest::CreateProtectedStaging { parent } => Ok(FsRequest::CreateProtectedStaging {
                parent: self.resolve_path(&parent)?,
            }),
            FsRequest::PublishProtectedReport {
                path,
                bytes,
                max_bytes,
            } => Ok(FsRequest::PublishProtectedReport {
                path: self.resolve_path(&path)?,
                bytes,
                max_bytes,
            }),
            FsRequest::WriteBytes { path, bytes } => Ok(FsRequest::WriteBytes {
                path: self.resolve_path(&path)?,
                bytes,
            }),
            FsRequest::AppendBytes { path, bytes } => Ok(FsRequest::AppendBytes {
                path: self.resolve_path(&path)?,
                bytes,
            }),
            FsRequest::CopyFile { from, to } => Ok(FsRequest::CopyFile {
                from: self.resolve_path(&from)?,
                to: self.resolve_path(&to)?,
            }),
            FsRequest::Rename { from, to } => Ok(FsRequest::Rename {
                from: self.resolve_path(&from)?,
                to: self.resolve_path(&to)?,
            }),
            FsRequest::PublishDirectory { from, to } => Ok(FsRequest::PublishDirectory {
                from: self.resolve_path(&from)?,
                to: self.resolve_path(&to)?,
            }),
            FsRequest::CreateDirAll(p) => Ok(FsRequest::CreateDirAll(self.resolve_path(&p)?)),
            FsRequest::RemoveFile(p) => Ok(FsRequest::RemoveFile(self.resolve_path(&p)?)),
            FsRequest::RemoveDir(p) => Ok(FsRequest::RemoveDir(self.resolve_path(&p)?)),
            FsRequest::RemoveDirAll(p) => Ok(FsRequest::RemoveDirAll(self.resolve_path(&p)?)),
            FsRequest::IsFile(p) => Ok(FsRequest::IsFile(self.resolve_path(&p)?)),
            FsRequest::IsDir(p) => Ok(FsRequest::IsDir(self.resolve_path(&p)?)),
            FsRequest::IsSymlink(p) => Ok(FsRequest::IsSymlink(self.resolve_path(&p)?)),
            FsRequest::Exists(p) => Ok(FsRequest::Exists(self.resolve_path(&p)?)),
            FsRequest::ReadLink(p) => Ok(FsRequest::ReadLink(self.resolve_path(&p)?)),
            FsRequest::SymlinkDir { target, link } => Ok(FsRequest::SymlinkDir {
                target: self.resolve_path(&target)?,
                link: self.resolve_path(&link)?,
            }),
            FsRequest::FileLen(p) => Ok(FsRequest::FileLen(self.resolve_path(&p)?)),
            FsRequest::ListDir(p) => Ok(FsRequest::ListDir(self.resolve_path(&p)?)),
            FsRequest::WalkFiles {
                root: walk_root,
                skip_dirs,
            } => Ok(FsRequest::WalkFiles {
                root: self.resolve_path(&walk_root)?,
                skip_dirs,
            }),
            FsRequest::CreateTempDir { parent, prefix } => {
                if prefix.is_empty()
                    || prefix.contains('/')
                    || prefix.contains('\\')
                    || prefix.contains("..")
                    || prefix.contains('\0')
                {
                    return Err(FsError::Configuration(format!(
                        "invalid temp directory prefix {prefix:?}"
                    )));
                }
                let scoped_parent = match parent {
                    Some(p) => self.resolve_path(&p)?,
                    None => root.clone(),
                };
                Ok(FsRequest::CreateTempDir {
                    parent: Some(scoped_parent),
                    prefix,
                })
            }
            FsRequest::CopyTreeFollowRoot {
                from,
                to,
                skip_names,
            } => Ok(FsRequest::CopyTreeFollowRoot {
                from: self.resolve_path(&from)?,
                to: self.resolve_path(&to)?,
                skip_names,
            }),
            FsRequest::FindExecutable(_) => Err(FsError::Configuration(
                "FindExecutable is not permitted when fs.root is set".into(),
            )),
        }
    }

    /// Refuse traversing through symlinked directories inside `self.root` for a single path.
    pub(super) fn check_path_symlinks<F>(
        &self,
        target: &Path,
        include_leaf: bool,
        mut is_symlink: F,
    ) -> Result<(), FsError>
    where
        F: FnMut(&Path) -> bool,
    {
        let Some(root) = &self.root else {
            return Ok(());
        };
        if is_symlink(root) {
            return Err(FsError::Io(format!(
                "configured fs.root {} must not be a symlink",
                root.display()
            )));
        }
        let Ok(rel) = target.strip_prefix(root) else {
            return Err(FsError::Configuration(format!(
                "path {} escapes configured fs.root {}",
                target.display(),
                root.display()
            )));
        };
        let segments: Vec<_> = rel.components().collect();
        let mut cur = root.clone();
        for (idx, seg) in segments.iter().enumerate() {
            cur.push(seg.as_os_str());
            let is_last = idx + 1 == segments.len();
            if (!is_last || include_leaf) && is_symlink(&cur) {
                return Err(FsError::Io(format!(
                    "refusing symlink traversal at {} under fs.root {}",
                    cur.display(),
                    root.display()
                )));
            }
        }
        Ok(())
    }

    /// Refuse traversing through symlinked directories inside `self.root`.
    pub(super) fn check_request_symlinks<F>(
        &self,
        request: &FsRequest,
        mut is_symlink: F,
    ) -> Result<(), FsError>
    where
        F: FnMut(&Path) -> bool,
    {
        if self.root.is_none() {
            return Ok(());
        }
        let mut check = |target: &Path, include_leaf: bool| -> Result<(), FsError> {
            self.check_path_symlinks(target, include_leaf, &mut is_symlink)
        };
        match request {
            FsRequest::IsSymlink(p) | FsRequest::ReadLink(p) | FsRequest::RemoveFile(p) => {
                check(p, false)
            }
            FsRequest::ReadBytes(p)
            | FsRequest::ReadPrivateTransfer { path: p, .. }
            | FsRequest::ReplacePrivateTransfer { path: p, .. }
            | FsRequest::ReadRootOwnedFile { path: p, .. }
            | FsRequest::ReadConfirmedProtectedReport { path: p, .. }
            | FsRequest::ReadRootOwnedExecutable { path: p, .. }
            | FsRequest::ConfirmDirectoryPublication(p)
            | FsRequest::CreateProtectedStaging { parent: p }
            | FsRequest::PublishProtectedReport { path: p, .. }
            | FsRequest::WriteBytes { path: p, .. }
            | FsRequest::AppendBytes { path: p, .. }
            | FsRequest::CreateDirAll(p)
            | FsRequest::RemoveDir(p)
            | FsRequest::RemoveDirAll(p)
            | FsRequest::IsFile(p)
            | FsRequest::IsDir(p)
            | FsRequest::Exists(p)
            | FsRequest::FileLen(p)
            | FsRequest::ListDir(p)
            | FsRequest::WalkFiles { root: p, .. } => check(p, true),
            FsRequest::CopyFile { from, to }
            | FsRequest::Rename { from, to }
            | FsRequest::PublishDirectory { from, to }
            | FsRequest::CopyTreeFollowRoot { from, to, .. } => {
                check(from, true)?;
                check(to, true)
            }
            FsRequest::SymlinkDir { target, link } => {
                check(target, true)?;
                check(link, false)
            }
            FsRequest::CreateTempDir {
                parent: Some(p), ..
            } => check(p, true),
            FsRequest::CreateTempDir { parent: None, .. } | FsRequest::FindExecutable(_) => Ok(()),
        }
    }
}

/// Prepared general-purpose filesystem operation over `forge-clients::fs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsRequest {
    ReadBytes(PathBuf),
    /// Open a private, singly linked file through no-follow directory descriptors.
    ReadPrivateTransfer {
        path: PathBuf,
        expected_bytes: usize,
    },
    /// Atomically replace a private file after syncing staged bytes and the parent.
    ReplacePrivateTransfer {
        path: PathBuf,
        bytes: Vec<u8>,
    },
    /// Read a bounded regular file beneath directories writable only by root.
    ReadRootOwnedFile {
        path: PathBuf,
        max_bytes: usize,
    },
    /// Read protected report bytes after flushing their inode and parent directory.
    ReadConfirmedProtectedReport {
        path: PathBuf,
        max_bytes: usize,
    },
    /// Read a root:root 0755 executable and validate its metadata on the same descriptor.
    ReadRootOwnedExecutable {
        path: PathBuf,
        max_bytes: usize,
    },
    /// Flush a previously published directory and its parent before acknowledging replay.
    ConfirmDirectoryPublication(PathBuf),
    /// Make a root-writable staging directory beneath an existing protected release root.
    CreateProtectedStaging {
        parent: PathBuf,
    },
    /// Publish a bounded report once beneath existing root-owned directories.
    ///
    /// The destination name is created only after the bytes are complete.
    /// An existing path is left unchanged.
    PublishProtectedReport {
        path: PathBuf,
        bytes: Vec<u8>,
        max_bytes: usize,
    },
    WriteBytes {
        path: PathBuf,
        bytes: Vec<u8>,
    },
    AppendBytes {
        path: PathBuf,
        bytes: Vec<u8>,
    },
    CopyFile {
        from: PathBuf,
        to: PathBuf,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    /// Flush a complete staging tree and atomically give it an unused sibling name.
    PublishDirectory {
        from: PathBuf,
        to: PathBuf,
    },
    CreateDirAll(PathBuf),
    RemoveFile(PathBuf),
    RemoveDir(PathBuf),
    RemoveDirAll(PathBuf),
    IsFile(PathBuf),
    IsDir(PathBuf),
    IsSymlink(PathBuf),
    Exists(PathBuf),
    ReadLink(PathBuf),
    SymlinkDir {
        target: PathBuf,
        link: PathBuf,
    },
    FileLen(PathBuf),
    ListDir(PathBuf),
    WalkFiles {
        root: PathBuf,
        skip_dirs: Vec<String>,
    },
    CreateTempDir {
        parent: Option<PathBuf>,
        prefix: String,
    },
    CopyTreeFollowRoot {
        from: PathBuf,
        to: PathBuf,
        skip_names: Vec<String>,
    },
    FindExecutable(String),
}

/// Typed response from an `FsRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsResponse {
    Bytes(Vec<u8>),
    Bool(bool),
    Len(u64),
    Path(PathBuf),
    OptPath(Option<PathBuf>),
    Entries(Vec<String>),
    Paths(Vec<PathBuf>),
    Unit,
}

/// Typed failure returned by `forge-clients::fs` implementations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsError {
    Io(String),
    Configuration(String),
    NotFound(String),
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "fs I/O error: {msg}"),
            Self::Configuration(msg) => write!(f, "fs configuration error: {msg}"),
            Self::NotFound(msg) => write!(f, "fs path not found: {msg}"),
        }
    }
}

impl Error for FsError {}
