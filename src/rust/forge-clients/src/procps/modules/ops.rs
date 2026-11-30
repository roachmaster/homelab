//! Composed dyn-compatible [`ProcpsOps`] trait.

use super::client::{PgrepOptions, PkillOptions, ProcpsClient, ProcpsPolicy};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedProcpsClient = ProcpsClient<SharedProcessIo>;

pub trait ProcpsOps: Send + Sync {
    fn policy(&self) -> &ProcpsPolicy;

    fn pgrep(
        &self,
        options: &PgrepOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn pkill(
        &self,
        options: &PkillOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> ProcpsOps for ProcpsClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &ProcpsPolicy {
        self.policy()
    }

    fn pgrep(
        &self,
        options: &PgrepOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.pgrep(options, timeout)
    }

    fn pkill(
        &self,
        options: &PkillOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.pkill(options, timeout)
    }
}
