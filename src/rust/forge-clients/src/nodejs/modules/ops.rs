//! Composed dyn-compatible [`NodeJsOps`] trait.

use super::client::{NodeJsClient, NodeJsPolicy, NodeScriptOptions, NpxOptions};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedNodeJsClient = NodeJsClient<SharedProcessIo>;

pub trait NodeJsOps: Send + Sync {
    fn policy(&self) -> &NodeJsPolicy;

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;

    fn run_script(
        &self,
        options: &NodeScriptOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn npx_run(
        &self,
        options: &NpxOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> NodeJsOps for NodeJsClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &NodeJsPolicy {
        self.policy()
    }

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version(timeout)
    }

    fn run_script(
        &self,
        options: &NodeScriptOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.run_script(options, timeout)
    }

    fn npx_run(
        &self,
        options: &NpxOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.npx_run(options, timeout)
    }
}
