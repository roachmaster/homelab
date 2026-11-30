//! Composed dyn-compatible [`AptOps`] trait.

use super::client::{AptClient, AptInstallOptions, AptPolicy, AptUpdateOptions, DpkgQueryOptions};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use crate::tool::BoundedText;
use forge_core::io_client::IoClient;

pub type BoxedAptClient = AptClient<SharedProcessIo>;

pub trait AptOps: Send + Sync {
    fn policy(&self) -> &AptPolicy;

    fn update(
        &self,
        options: &AptUpdateOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn install(
        &self,
        options: &AptInstallOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn dpkg_query(
        &self,
        options: &DpkgQueryOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError>;
}

impl<P> AptOps for AptClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &AptPolicy {
        self.policy()
    }

    fn update(
        &self,
        options: &AptUpdateOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.update(options, timeout)
    }

    fn install(
        &self,
        options: &AptInstallOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.install(options, timeout)
    }

    fn dpkg_query(
        &self,
        options: &DpkgQueryOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        self.dpkg_query(options, timeout)
    }
}
