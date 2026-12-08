//! Synchronous remote-node client: addressed calls, the client port, and the read task.

mod call;
mod command;
mod task;

pub use call::{validate_reply, NodeCall, NodeReply, RemoteNodeClient};
pub use command::{NodeCommand, CONTRACT_VERSION, NODE_INFO};
pub use task::{ReadNodeInput, ReadNodeTask};

#[cfg(test)]
mod tests;
