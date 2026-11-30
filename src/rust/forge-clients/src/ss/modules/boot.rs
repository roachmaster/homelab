//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `ss`.

use super::super::{SS_BINDING, SS_GROUP_ID};
use super::client::{SsClient, SsPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type SsSpyClient<C = SystemProcessClient> = SsClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemorySsClient = SsClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct SsFactory<P = SystemProcessClient> {
    client: P,
    policy: SsPolicy,
}

impl<P> SsFactory<P> {
    pub fn new(client: P, policy: SsPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<SsClient<P>> for SsFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<SsClient<P>, Self::Error> {
        Ok(SsClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: SsPolicy,
) -> Result<PreparedGroup<SsFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: SsPolicy,
) -> Result<PreparedGroup<SsFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        SS_GROUP_ID,
        &[SS_BINDING],
        &[],
        SsFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_ss<C>(inner: C, recorder: ProcessSpyRecorder, policy: SsPolicy) -> SsSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    SsClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_ss(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: SsPolicy,
) -> MemorySsClient {
    SsClient::new(double, policy)
}
