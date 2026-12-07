//! Local node observation: the projection a destination reports and the source a host adapts.

use crate::error::RemoteError;
use crate::target::valid_token;
use forge_core::io_client::IoClient;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeInfo {
    pub node: String,
    pub target_os: String,
    pub target_arch: String,
}
impl NodeInfo {
    pub fn validate(&self) -> Result<(), RemoteError> {
        if [&self.node, &self.target_os, &self.target_arch]
            .iter()
            .all(|v| valid_token(v))
        {
            Ok(())
        } else {
            Err(RemoteError::InvalidResponse)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadNodeInfo;
/// Local observation seam. A host adapts its existing system client here; the
/// remote contract does not import a concrete system client or assume health probes.
pub trait NodeInfoSource:
    IoClient<Request = ReadNodeInfo, Response = NodeInfo, Error = RemoteError>
{
}
impl<T: IoClient<Request = ReadNodeInfo, Response = NodeInfo, Error = RemoteError> + ?Sized>
    NodeInfoSource for T
{
}
