//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `systemd`.

use super::super::{SYSTEMD_BINDING, SYSTEMD_GROUP_ID};
use super::client::{SystemdClient, SystemdPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type SystemdSpyClient<C = SystemProcessClient> = SystemdClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemorySystemdClient = SystemdClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct SystemdFactory<P = SystemProcessClient> {
    client: P,
    policy: SystemdPolicy,
}

impl<P> SystemdFactory<P> {
    pub fn new(client: P, policy: SystemdPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<SystemdClient<P>> for SystemdFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<SystemdClient<P>, Self::Error> {
        Ok(SystemdClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: SystemdPolicy,
) -> Result<PreparedGroup<SystemdFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: SystemdPolicy,
) -> Result<PreparedGroup<SystemdFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        SYSTEMD_GROUP_ID,
        &[SYSTEMD_BINDING],
        &[],
        SystemdFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_systemd<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: SystemdPolicy,
) -> SystemdSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    SystemdClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_systemd(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: SystemdPolicy,
) -> MemorySystemdClient {
    SystemdClient::new(double, policy)
}
