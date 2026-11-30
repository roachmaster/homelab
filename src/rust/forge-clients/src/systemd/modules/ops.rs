//! Composed dyn-compatible [`SystemdOps`] trait.

use super::client::{JournalctlOptions, SystemctlOptions, SystemdClient, SystemdPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use crate::tool::BoundedText;
use forge_core::io_client::IoClient;

pub type BoxedSystemdClient = SystemdClient<SharedProcessIo>;

pub trait SystemdOps: Send + Sync {
    fn policy(&self) -> &SystemdPolicy;

    fn start(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn stop(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn restart(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn is_active(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn is_enabled(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn status(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError>;

    fn journalctl(
        &self,
        options: &JournalctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError>;
}

impl<P> SystemdOps for SystemdClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &SystemdPolicy {
        self.policy()
    }

    fn start(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.start(options, timeout)
    }

    fn stop(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.stop(options, timeout)
    }

    fn restart(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.restart(options, timeout)
    }

    fn is_active(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.is_active(options, timeout)
    }

    fn is_enabled(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.is_enabled(options, timeout)
    }

    fn status(
        &self,
        options: &SystemctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        self.status(options, timeout)
    }

    fn journalctl(
        &self,
        options: &JournalctlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        self.journalctl(options, timeout)
    }
}
