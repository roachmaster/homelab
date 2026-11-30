//! Composed dyn-compatible [`UnameOps`] trait.

use super::client::{UnameClient, UnamePolicy, UnameQueryOptions};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use crate::tool::BoundedText;
use forge_core::io_client::IoClient;

pub type BoxedUnameClient = UnameClient<SharedProcessIo>;

pub trait UnameOps: Send + Sync {
    fn policy(&self) -> &UnamePolicy;

    fn query(
        &self,
        options: UnameQueryOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError>;
}

impl<P> UnameOps for UnameClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &UnamePolicy {
        self.policy()
    }

    fn query(
        &self,
        options: UnameQueryOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        self.query(options, timeout)
    }
}
