//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `apt`.

use super::super::{APT_BINDING, APT_GROUP_ID};
use super::client::{AptClient, AptPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type AptSpyClient<C = SystemProcessClient> = AptClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryAptClient = AptClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct AptFactory<P = SystemProcessClient> {
    client: P,
    policy: AptPolicy,
}

impl<P> AptFactory<P> {
    pub fn new(client: P, policy: AptPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<AptClient<P>> for AptFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<AptClient<P>, Self::Error> {
        Ok(AptClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: AptPolicy,
) -> Result<PreparedGroup<AptFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: AptPolicy,
) -> Result<PreparedGroup<AptFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        APT_GROUP_ID,
        &[APT_BINDING],
        &[],
        AptFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_apt<C>(inner: C, recorder: ProcessSpyRecorder, policy: AptPolicy) -> AptSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    AptClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_apt(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: AptPolicy,
) -> MemoryAptClient {
    AptClient::new(double, policy)
}
