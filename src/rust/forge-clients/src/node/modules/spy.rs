//! Type aliases and constructors for spying on node `IoClient` calls.

use super::client::{NodeError, NodeRequest, NodeResponse};
use crate::spy::{SpyEntry, SpyIoClient, SpyRecorder};
use forge_core::io_client::IoClient;

/// Recorded entry type for node observation invocations.
pub type NodeSpyEntry = SpyEntry<NodeRequest, NodeResponse, NodeError>;

/// Shared spy recorder for node observation invocations.
pub type NodeSpyRecorder = SpyRecorder<NodeRequest, NodeResponse, NodeError>;

/// Spy decorator over any node `IoClient`.
pub type NodeSpyIoClient<C> = SpyIoClient<C, NodeError>;

/// Construct a [`NodeSpyIoClient`] delegating to `inner` while recording to `recorder`.
pub fn spy_node<C>(inner: C, recorder: NodeSpyRecorder) -> NodeSpyIoClient<C>
where
    C: IoClient<Request = NodeRequest, Response = NodeResponse, Error = NodeError>,
{
    SpyIoClient::new(inner, recorder)
}
