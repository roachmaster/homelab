//! Composed dyn-compatible [`SshOps`] trait.

use super::client::{ScpCopyFromOptions, ScpCopyToOptions, SshClient, SshExecOptions, SshPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedSshClient = SshClient<SharedProcessIo>;

pub trait SshOps: Send + Sync {
    fn policy(&self) -> &SshPolicy;

    fn exec(
        &self,
        options: &SshExecOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn scp_copy_to(
        &self,
        options: &ScpCopyToOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn scp_copy_from(
        &self,
        options: &ScpCopyFromOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> SshOps for SshClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &SshPolicy {
        self.policy()
    }

    fn exec(
        &self,
        options: &SshExecOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.exec(options, timeout)
    }

    fn scp_copy_to(
        &self,
        options: &ScpCopyToOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.scp_copy_to(options, timeout)
    }

    fn scp_copy_from(
        &self,
        options: &ScpCopyFromOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.scp_copy_from(options, timeout)
    }
}
