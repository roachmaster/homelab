//! The only remote command and its route identity.

use forge_core::ingress::Payload;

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
