//! Narrow synchronous local node-observation `IoClient` and [`NodeOps`] facade.

mod client;
#[cfg(any(test, feature = "test-doubles"))]
mod memory;
mod ops;
mod spy;
#[cfg(test)]
mod tests;

pub use client::{
    register, NodeClient, NodeClientFactory, NodeCommand, NodeConfig, NodeConfigError, NodeError,
    NodeFactories, NodeInfo, NodeRequest, NodeResponse, NodeState, NodeStatus, NodeTask,
    CLIENT_BINDING, MAX_NODE_ID_BYTES, NODE_BINDING,
};
#[cfg(any(test, feature = "test-doubles"))]
pub use memory::MemoryNodeClient;
pub use ops::{DynNodeIo, NodeOps, NodeService};
pub use spy::{spy_node, NodeSpyEntry, NodeSpyIoClient, NodeSpyRecorder};
