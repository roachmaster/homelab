use crate::error::RemoteError;
use crate::node_info::NodeInfo;
use crate::target::Target;
use forge_core::ingress::{Envelope, Header, Payload, Response, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::task::Task;

pub const NODE_INFO: &str = "node.info";
pub const CONTRACT_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeCommand {
    Info,
}
impl Payload for NodeCommand {
    type Kind = Self;
    fn kind(&self) -> Self {
        *self
    }
}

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

/// Task input owns business addressing; the task prepares the canonical info
/// route and typed body rather than asking the network client to assemble them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadNodeInput {
    pub target: Target,
    pub request_id: String,
    pub correlation_id: Option<String>,
    pub expires_unix_ms: u64,
}
pub struct ReadNodeTask<C> {
    client: C,
}
impl<C> ReadNodeTask<C> {
    pub fn new(client: C) -> Self {
        Self { client }
    }
}
impl<C: RemoteNodeClient> Task for ReadNodeTask<C> {
    type Input = ReadNodeInput;
    type Output = NodeReply;
    type Error = RemoteError;
    fn run(&self, input: ReadNodeInput) -> Result<NodeReply, RemoteError> {
        let mut header = Header::new(
            RouteKey::new(NODE_INFO, CONTRACT_VERSION).expect("static route"),
            input.request_id,
        )
        .map_err(|_| RemoteError::InvalidRequest)?;
        if let Some(id) = input.correlation_id {
            header = header
                .with_correlation_id(id)
                .map_err(|_| RemoteError::InvalidRequest)?;
        }
        let call = NodeCall {
            target: input.target,
            request: Envelope::new(header, NodeCommand::Info),
            expires_unix_ms: input.expires_unix_ms,
        };
        let reply = self.client.execute(call.clone())?;
        validate_reply(&call, &reply)?;
        Ok(reply)
    }
}
