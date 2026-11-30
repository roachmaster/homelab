//! Composed dyn-compatible [`GpgOps`] trait.

use super::client::{GpgClient, GpgPolicy, GpgShowKeysOptions};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use crate::tool::BoundedText;
use forge_core::io_client::IoClient;

pub type BoxedGpgClient = GpgClient<SharedProcessIo>;

pub trait GpgOps: Send + Sync {
    fn policy(&self) -> &GpgPolicy;

    fn show_keys(
        &self,
        options: &GpgShowKeysOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError>;

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;
}

impl<P> GpgOps for GpgClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &GpgPolicy {
        self.policy()
    }

    fn show_keys(
        &self,
        options: &GpgShowKeysOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        self.show_keys(options, timeout)
    }

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version(timeout)
    }
}
