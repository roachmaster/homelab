//! Typed filesystem I/O request, response, and entry contracts.

use super::error::FsError;
use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

pub(crate) const WRITE_JOURNAL: &str = ".forge-write-journal";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsRequest {
    List { path: PathBuf, max_entries: usize },
    Read { path: PathBuf, max_bytes: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsResponse {
    Listed(Vec<FsEntry>),
    Read(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsEntry {
    pub name: OsString,
    pub kind: EntryKind,
    /// Native no-follow metadata length, not recursively computed directory size.
    pub size_bytes: u64,
}

pub(super) fn components(path: &Path) -> Result<Vec<OsString>, FsError> {
    path.components()
        .filter_map(|part| match part {
            Component::CurDir => None,
            Component::Normal(name) => Some(Ok(name.to_owned())),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                Some(Err(FsError::InvalidPath(path.into())))
            }
        })
        .collect()
}
