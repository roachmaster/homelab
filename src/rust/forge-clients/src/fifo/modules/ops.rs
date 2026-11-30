//! Composed dyn-compatible [`FifoOps`] trait.

use super::client::{FifoClient, FifoCreateOptions, FifoPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedFifoClient = FifoClient<SharedProcessIo>;

pub trait FifoOps: Send + Sync {
    fn policy(&self) -> &FifoPolicy;

    fn create(
        &self,
        options: &FifoCreateOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> FifoOps for FifoClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &FifoPolicy {
        self.policy()
    }

    fn create(
        &self,
        options: &FifoCreateOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.create(options, timeout)
    }
}
