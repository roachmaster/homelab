//! Composed dyn-compatible [`MakeOps`] trait.

use super::client::{MakeClient, MakePolicy, MakeRunOptions};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

/// Object-safe type alias for [`MakeClient`] backed by a dynamically selected process core.
pub type BoxedMakeClient = MakeClient<SharedProcessIo>;

/// Dyn-compatible `make` facade exposed over a boot-selected process core.
pub trait MakeOps: Send + Sync {
    fn policy(&self) -> &MakePolicy;

    fn run(
        &self,
        options: &MakeRunOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> MakeOps for MakeClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &MakePolicy {
        self.policy()
    }

    fn run(
        &self,
        options: &MakeRunOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.run(options, timeout)
    }
}
