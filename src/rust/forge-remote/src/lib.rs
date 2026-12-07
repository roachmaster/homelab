//! Synchronous, typed node-info conversation. No network, serialization or TLS.
//!
//! Destination callers are trusted adapters: authenticating a peer is their job.
//! The destination independently authorizes the verified subject before dispatch.

mod error;
mod node_info;
mod remote;
mod target;

pub use error::RemoteError;
pub use node_info::{NodeInfo, NodeInfoSource, ReadNodeInfo};
pub use remote::{
    now_unix_ms, validate_reply, Authorize, Destination, NodeCall, NodeCommand, NodeReply,
    ReadNodeInput, ReadNodeTask, RemoteNodeClient, CONTRACT_VERSION, NODE_INFO,
};
pub use target::{valid_token, Target, MAX_TOKEN_BYTES};
