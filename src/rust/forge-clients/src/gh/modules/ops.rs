//! Composed dyn-compatible [`GhOps`] trait.

use super::client::{GhApiOptions, GhClient, GhPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedGhClient = GhClient<SharedProcessIo>;

pub trait GhOps: Send + Sync {
    fn policy(&self) -> &GhPolicy;

    fn api(
        &self,
        options: &GhApiOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn auth_setup_git(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;

    fn auth_status(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;
}

impl<P> GhOps for GhClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &GhPolicy {
        self.policy()
    }

    fn api(
        &self,
        options: &GhApiOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.api(options, timeout)
    }

    fn auth_setup_git(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.auth_setup_git(timeout)
    }

    fn auth_status(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.auth_status(timeout)
    }

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version(timeout)
    }
}
