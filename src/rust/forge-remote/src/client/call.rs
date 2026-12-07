//! Addressed call and reply, reply checks, and the client port.

use super::command::NodeCommand;
use crate::error::RemoteError;
use crate::node_info::NodeInfo;
use crate::target::Target;
use forge_core::ingress::{Envelope, Response};
use forge_core::io_client::IoClient;

/// Absolute wall-clock deadline is carried unchanged between adapters. Nodes
/// require adequately synchronized clocks; this is not a shared monotonic clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeCall {
    pub target: Target,
    pub request: Envelope<NodeCommand>,
    pub expires_unix_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeReply {
    pub responder: Target,
    pub response: Response<NodeInfo>,
}

/// Validate the same target/incarnation, route/version, request/correlation and
/// bounded projection on a successful reply. This does not authenticate it.
pub fn validate_reply(call: &NodeCall, reply: &NodeReply) -> Result<(), RemoteError> {
    if reply.responder != call.target
        || reply.response.payload.node != call.target.node()
        || reply.response.header != (&call.request.header).into()
    {
        return Err(RemoteError::InvalidResponse);
    }
    reply.response.payload.validate()
}

/// Small consumer-owned port; implementations execute an already prepared call.
/// Adapters authenticate peers, preserve metadata and validate replies, enforce
/// configured bounds/deadlines and never silently retry. Trait typing alone does
/// not prove these behavioral obligations.
pub trait RemoteNodeClient:
    IoClient<Request = NodeCall, Response = NodeReply, Error = RemoteError>
{
}
impl<T: IoClient<Request = NodeCall, Response = NodeReply, Error = RemoteError> + ?Sized>
    RemoteNodeClient for T
{
}
