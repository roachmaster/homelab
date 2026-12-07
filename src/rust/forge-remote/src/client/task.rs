//! Read-node task: prepare the canonical info call and check the reply.

use super::call::{validate_reply, NodeCall, NodeReply, RemoteNodeClient};
use super::command::{NodeCommand, CONTRACT_VERSION, NODE_INFO};
use crate::error::RemoteError;
use crate::target::Target;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::task::Task;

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
