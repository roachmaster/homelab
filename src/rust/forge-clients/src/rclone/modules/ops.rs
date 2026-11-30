//! Composed dyn-compatible [`RcloneOps`] trait.

use super::client::{RcloneClient, RclonePolicy, RcloneTargetOptions, RcloneTransferOptions};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use crate::tool::BoundedText;
use forge_core::io_client::IoClient;

pub type BoxedRcloneClient = RcloneClient<SharedProcessIo>;

pub trait RcloneOps: Send + Sync {
    fn policy(&self) -> &RclonePolicy;

    fn copy(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn sync(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn ls(
        &self,
        options: &RcloneTargetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError>;

    fn size(
        &self,
        options: &RcloneTargetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn check(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> RcloneOps for RcloneClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &RclonePolicy {
        self.policy()
    }

    fn copy(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.copy(options, timeout)
    }

    fn sync(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.sync(options, timeout)
    }

    fn ls(
        &self,
        options: &RcloneTargetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        self.ls(options, timeout)
    }

    fn size(
        &self,
        options: &RcloneTargetOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.size(options, timeout)
    }

    fn check(
        &self,
        options: &RcloneTransferOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.check(options, timeout)
    }
}
