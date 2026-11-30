//! Composed dyn-compatible [`TrunkOps`] trait.

use super::client::{TrunkBuildOptions, TrunkClient, TrunkPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedTrunkClient = TrunkClient<SharedProcessIo>;

pub trait TrunkOps: Send + Sync {
    fn policy(&self) -> &TrunkPolicy;

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;

    fn build(
        &self,
        options: &TrunkBuildOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> TrunkOps for TrunkClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &TrunkPolicy {
        self.policy()
    }

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version(timeout)
    }

    fn build(
        &self,
        options: &TrunkBuildOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.build(options, timeout)
    }
}
