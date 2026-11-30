//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `kill`.

use super::super::{KILL_BINDING, KILL_GROUP_ID};
use super::client::{KillClient, KillPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type KillSpyClient<C = SystemProcessClient> = KillClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryKillClient = KillClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct KillFactory<P = SystemProcessClient> {
    client: P,
    policy: KillPolicy,
}

impl<P> KillFactory<P> {
    pub fn new(client: P, policy: KillPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<KillClient<P>> for KillFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<KillClient<P>, Self::Error> {
        Ok(KillClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: KillPolicy,
) -> Result<PreparedGroup<KillFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: KillPolicy,
) -> Result<PreparedGroup<KillFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        KILL_GROUP_ID,
        &[KILL_BINDING],
        &[],
        KillFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_kill<C>(inner: C, recorder: ProcessSpyRecorder, policy: KillPolicy) -> KillSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    KillClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_kill(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: KillPolicy,
) -> MemoryKillClient {
    KillClient::new(double, policy)
}
