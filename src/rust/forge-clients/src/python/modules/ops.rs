//! Composed dyn-compatible [`PythonOps`] trait.

use super::client::{PythonClient, PythonModuleOptions, PythonPolicy, PythonScriptOptions};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedPythonClient = PythonClient<SharedProcessIo>;

pub trait PythonOps: Send + Sync {
    fn policy(&self) -> &PythonPolicy;

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;

    fn run_script(
        &self,
        options: &PythonScriptOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn run_module(
        &self,
        options: &PythonModuleOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> PythonOps for PythonClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &PythonPolicy {
        self.policy()
    }

    fn version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.version(timeout)
    }

    fn run_script(
        &self,
        options: &PythonScriptOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.run_script(options, timeout)
    }

    fn run_module(
        &self,
        options: &PythonModuleOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.run_module(options, timeout)
    }
}
