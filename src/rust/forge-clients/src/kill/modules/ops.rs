//! Composed dyn-compatible [`KillOps`] trait.

use super::client::{KillClient, KillPolicy, Signal};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

pub type BoxedKillClient = KillClient<SharedProcessIo>;

pub trait KillOps: Send + Sync {
    fn policy(&self) -> &KillPolicy;

    fn send(
        &self,
        pid: u32,
        signal: Signal,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn probe(&self, pid: u32, timeout: TimeoutPolicy) -> Result<bool, ProcessError>;
}

impl<P> KillOps for KillClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &KillPolicy {
        self.policy()
    }

    fn send(
        &self,
        pid: u32,
        signal: Signal,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.send(pid, signal, timeout)
    }

    fn probe(&self, pid: u32, timeout: TimeoutPolicy) -> Result<bool, ProcessError> {
        self.probe(pid, timeout)
    }
}
