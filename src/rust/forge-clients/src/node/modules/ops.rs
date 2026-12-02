//! Composed dyn-compatible [`NodeOps`] trait over raw [`DynNodeIo`] cores.

use super::client::{NodeError, NodeInfo, NodeRequest, NodeResponse, NodeStatus};
use forge_core::io_client::IoClient;
use std::sync::Arc;

/// Object-safe node `IoClient` trait object alias.
pub type DynNodeIo =
    dyn IoClient<Request = NodeRequest, Response = NodeResponse, Error = NodeError> + Send + Sync;

/// Dyn-compatible domain facade over a boot-selected node observation core.
pub trait NodeOps: Send + Sync {
    /// Execute a prepared `NodeRequest` on the underlying `IoClient` core.
    fn execute(&self, request: NodeRequest) -> Result<NodeResponse, NodeError>;

    /// Query the configured node identity and compile target.
    fn info(&self) -> Result<NodeInfo, NodeError> {
        match self.execute(NodeRequest::Info)? {
            NodeResponse::Info(info) => Ok(info),
            _ => Err(NodeError::UnexpectedResponse),
        }
    }

    /// Query the client's responsiveness and instance uptime.
    fn status(&self) -> Result<NodeStatus, NodeError> {
        match self.execute(NodeRequest::Status)? {
            NodeResponse::Status(status) => Ok(status),
            _ => Err(NodeError::UnexpectedResponse),
        }
    }

    /// Access the underlying raw `IoClient` handle.
    fn raw(&self) -> &Arc<DynNodeIo>;
}

/// Standard [`NodeOps`] implementation backed by `Arc<DynNodeIo>`.
#[derive(Clone)]
pub struct NodeService {
    io: Arc<DynNodeIo>,
}

impl std::fmt::Debug for NodeService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeService").finish_non_exhaustive()
    }
}

impl NodeService {
    /// Wrap any `IoClient` core into a [`NodeService`].
    pub fn from_io<C>(client: C) -> Self
    where
        C: IoClient<Request = NodeRequest, Response = NodeResponse, Error = NodeError>
            + Send
            + Sync
            + 'static,
    {
        Self {
            io: Arc::new(client),
        }
    }

    /// Construct from an existing `Arc<DynNodeIo>`.
    pub fn new(io: Arc<DynNodeIo>) -> Self {
        Self { io }
    }
}

impl NodeOps for NodeService {
    fn execute(&self, request: NodeRequest) -> Result<NodeResponse, NodeError> {
        self.io.execute(request)
    }

    fn raw(&self) -> &Arc<DynNodeIo> {
        &self.io
    }
}
