//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `ssh`.

use super::super::{SSH_BINDING, SSH_GROUP_ID};
use super::client::{SshClient, SshPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type SshSpyClient<C = SystemProcessClient> = SshClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemorySshClient = SshClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct SshFactory<P = SystemProcessClient> {
    client: P,
    policy: SshPolicy,
}

impl<P> SshFactory<P> {
    pub fn new(client: P, policy: SshPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<SshClient<P>> for SshFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<SshClient<P>, Self::Error> {
        Ok(SshClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: SshPolicy,
) -> Result<PreparedGroup<SshFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: SshPolicy,
) -> Result<PreparedGroup<SshFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        SSH_GROUP_ID,
        &[SSH_BINDING],
        &[],
        SshFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_ssh<C>(inner: C, recorder: ProcessSpyRecorder, policy: SshPolicy) -> SshSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    SshClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_ssh(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: SshPolicy,
) -> MemorySshClient {
    SshClient::new(double, policy)
}
