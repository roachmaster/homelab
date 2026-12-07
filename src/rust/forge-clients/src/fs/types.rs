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
                || root.components().any(|c| c == Component::ParentDir)
            {
                return Err(format!(
                    "fs.root {:?} must be an absolute path without parent segments",
                    root
                ));
            }
        }
        Ok(())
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
