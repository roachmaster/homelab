//! Synchronous, typed node-info conversation. No network, serialization or TLS.
//!
//! Destination callers are trusted adapters: authenticating a peer is their job.
//! The destination independently authorizes the verified subject before dispatch.

mod destination;
mod error;
mod node_info;
mod remote;
mod target;

pub use destination::{now_unix_ms, Authorize, Destination};
pub use error::RemoteError;
pub use node_info::{NodeInfo, NodeInfoSource, ReadNodeInfo};
pub use remote::{
    validate_reply, NodeCall, NodeCommand, NodeReply, ReadNodeInput, ReadNodeTask,
    RemoteNodeClient, CONTRACT_VERSION, NODE_INFO,
};
pub use target::{valid_token, Target, MAX_TOKEN_BYTES};
