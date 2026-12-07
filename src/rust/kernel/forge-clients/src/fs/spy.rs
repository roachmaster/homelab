//! Type aliases and constructors for spying on `forge-clients::fs` `IoClient` calls.

use super::types::{FsError, FsRequest, FsResponse};
use crate::spy::{SpyEntry, SpyIoClient, SpyRecorder};
use forge_core::io_client::IoClient;

/// Cloneable snapshot of [`FsError`] captured in [`FsSpyEntry`].
pub type RecordedFsError = FsError;

/// Recorded entry type for filesystem invocations.
pub type FsSpyEntry = SpyEntry<FsRequest, FsResponse, RecordedFsError>;

/// Shared spy recorder for filesystem invocations.
pub type FsSpyRecorder = SpyRecorder<FsRequest, FsResponse, RecordedFsError>;

/// Spy decorator over any filesystem `IoClient`.
pub type FsSpyIoClient<C> = SpyIoClient<C, RecordedFsError>;

/// Construct an [`FsSpyIoClient`] delegating to `inner` while recording to `recorder`.
pub fn spy_fs<C>(inner: C, recorder: FsSpyRecorder) -> FsSpyIoClient<C>
where
    C: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError>,
{
    SpyIoClient::with_error_snapshot(inner, recorder, Clone::clone)
}
