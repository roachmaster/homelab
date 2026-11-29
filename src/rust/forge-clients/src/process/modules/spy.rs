//! Type aliases and constructors for spying on bounded process `IoClient` calls.

use super::types::{ProcessError, ProcessRequest, ProcessResponse};
use crate::spy::{SpyEntry, SpyIoClient, SpyRecorder};
use forge_core::io_client::IoClient;

/// Recorded entry type for bounded process invocations.
pub type ProcessSpyEntry = SpyEntry<ProcessRequest, ProcessResponse, ProcessError>;

/// Shared spy recorder for bounded process invocations.
pub type ProcessSpyRecorder = SpyRecorder<ProcessRequest, ProcessResponse, ProcessError>;

/// Spy decorator over any bounded process `IoClient`.
pub type ProcessSpyIoClient<C> = SpyIoClient<C, ProcessError>;

/// Construct a [`ProcessSpyIoClient`] delegating to `inner` while recording to `recorder`.
pub fn spy_process<C>(inner: C, recorder: ProcessSpyRecorder) -> ProcessSpyIoClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    SpyIoClient::new(inner, recorder)
}
