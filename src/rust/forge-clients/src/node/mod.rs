//! Narrow synchronous local node-observation `IoClient` and [`NodeOps`] facade.

mod modules;

/// Binding identifier published when the `node` client is enabled in `FacadeConfig`.
pub const NODE_BINDING: &str = "forge.clients.node";

pub use modules::client::{
    register, NodeClient, NodeClientFactory, NodeCommand, NodeConfig, NodeConfigError, NodeError,
    NodeFactories, NodeInfo, NodeRequest, NodeResponse, NodeState, NodeStatus, NodeTask,
    CLIENT_BINDING, MAX_NODE_ID_BYTES,
};
#[cfg(any(test, feature = "test-doubles"))]
pub use modules::memory::MemoryNodeClient;
pub use modules::ops::{DynNodeIo, NodeOps, NodeService};
pub use modules::spy::{spy_node, NodeSpyEntry, NodeSpyIoClient, NodeSpyRecorder};
