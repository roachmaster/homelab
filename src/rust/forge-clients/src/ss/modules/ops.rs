//! Composed dyn-compatible [`SsOps`] trait.

use super::client::{SsClient, SsListOptions, SsPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use crate::tool::BoundedText;
use forge_core::io_client::IoClient;

pub type BoxedSsClient = SsClient<SharedProcessIo>;

pub trait SsOps: Send + Sync {
    fn policy(&self) -> &SsPolicy;

    fn list(
        &self,
        options: &SsListOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError>;
}

impl<P> SsOps for SsClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &SsPolicy {
        self.policy()
    }

    fn list(
        &self,
        options: &SsListOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        self.list(options, timeout)
    }
}
