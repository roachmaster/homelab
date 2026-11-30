//! Composed dyn-compatible [`RustcOps`] trait.

use super::client::{RustcClient, RustcCompileOptions, RustcPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedRustcClient = RustcClient<SharedProcessIo>;

pub trait RustcOps: Send + Sync {
    fn policy(&self) -> &RustcPolicy;

    fn compile(
        &self,
        options: &RustcCompileOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;

    fn version_verbose(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;
}

impl<P> RustcOps for RustcClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &RustcPolicy {
        self.policy()
    }

    fn compile(
        &self,
        options: &RustcCompileOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.compile(options, timeout)
    }

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version(timeout)
    }

    fn version_verbose(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version_verbose(timeout)
    }
}
