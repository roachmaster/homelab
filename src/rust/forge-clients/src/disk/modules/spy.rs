//! Type aliases and constructors for spying on disk `IoClient` calls.

use super::client::{DiskError, DiskOperation, DiskRequest, DiskResponse};
use crate::spy::{SpyEntry, SpyIoClient, SpyRecorder};
use forge_core::io_client::IoClient;
use std::path::PathBuf;

/// Cloneable snapshot of [`DiskError`] captured in [`DiskSpyEntry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordedDiskError {
    InvalidPath {
        operation: DiskOperation,
        path: PathBuf,
    },
    NotDirectory {
        operation: DiskOperation,
        path: PathBuf,
    },
    Io {
        operation: DiskOperation,
        path: PathBuf,
        message: String,
    },
    StatePoisoned,
}

impl RecordedDiskError {
    /// Capture an immutable, `Clone`-able summary of a [`DiskError`].
    pub fn from_error(err: &DiskError) -> Self {
        match err {
            DiskError::InvalidPath { operation, path } => Self::InvalidPath {
                operation: *operation,
                path: path.clone(),
            },
            DiskError::NotDirectory { operation, path } => Self::NotDirectory {
                operation: *operation,
                path: path.clone(),
            },
            DiskError::Io {
                operation,
                path,
                source,
            } => Self::Io {
                operation: *operation,
                path: path.clone(),
                message: source.to_string(),
            },
            DiskError::StatePoisoned => Self::StatePoisoned,
        }
    }
}

/// Recorded entry type for disk invocations.
pub type DiskSpyEntry = SpyEntry<DiskRequest, DiskResponse, RecordedDiskError>;

/// Shared spy recorder for disk invocations.
pub type DiskSpyRecorder = SpyRecorder<DiskRequest, DiskResponse, RecordedDiskError>;

/// Spy decorator over any disk `IoClient`.
pub type DiskSpyIoClient<C> = SpyIoClient<C, RecordedDiskError>;

/// Construct a [`DiskSpyIoClient`] delegating to `inner` while recording to `recorder`.
pub fn spy_disk<C>(inner: C, recorder: DiskSpyRecorder) -> DiskSpyIoClient<C>
where
    C: IoClient<Request = DiskRequest, Response = DiskResponse, Error = DiskError>,
{
    SpyIoClient::with_error_snapshot(inner, recorder, RecordedDiskError::from_error)
}
