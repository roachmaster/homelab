//! Composed dyn-compatible [`CargoOps`] trait.

use super::client::{
    CargoClient, CargoFmtOptions, CargoMetadataOptions, CargoOptions, CargoPolicy,
};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

/// Object-safe type alias for [`CargoClient`] backed by a dynamically selected process core.
pub type BoxedCargoClient = CargoClient<SharedProcessIo>;

/// Dyn-compatible `cargo` facade exposed over a boot-selected process core.
pub trait CargoOps: Send + Sync {
    fn policy(&self) -> &CargoPolicy;

    fn check(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn build(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn test(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn clippy(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn fmt(
        &self,
        options: &CargoFmtOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn metadata(
        &self,
        options: &CargoMetadataOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn rustc_version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError>;

    fn rustc_version_verbose(
        &self,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> CargoOps for CargoClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &CargoPolicy {
        self.policy()
    }

    fn check(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.check(options, timeout)
    }

    fn build(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.build(options, timeout)
    }

    fn test(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.test(options, timeout)
    }

    fn clippy(
        &self,
        options: &CargoOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.clippy(options, timeout)
    }

    fn fmt(
        &self,
        options: &CargoFmtOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.fmt(options, timeout)
    }

    fn metadata(
        &self,
        options: &CargoMetadataOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.metadata(options, timeout)
    }

    fn rustc_version(&self, timeout: TimeoutPolicy) -> Result<ProcessResponse, ProcessError> {
        self.rustc_version(timeout)
    }

    fn rustc_version_verbose(
        &self,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.rustc_version_verbose(timeout)
    }
}
