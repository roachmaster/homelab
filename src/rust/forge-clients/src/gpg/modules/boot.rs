//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `gpg`.

use super::super::{GPG_BINDING, GPG_GROUP_ID};
use super::client::{GpgClient, GpgPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type GpgSpyClient<C = SystemProcessClient> = GpgClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryGpgClient = GpgClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct GpgFactory<P = SystemProcessClient> {
    client: P,
    policy: GpgPolicy,
}

impl<P> GpgFactory<P> {
    pub fn new(client: P, policy: GpgPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<GpgClient<P>> for GpgFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<GpgClient<P>, Self::Error> {
        Ok(GpgClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: GpgPolicy,
) -> Result<PreparedGroup<GpgFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: GpgPolicy,
) -> Result<PreparedGroup<GpgFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        GPG_GROUP_ID,
        &[GPG_BINDING],
        &[],
        GpgFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_gpg<C>(inner: C, recorder: ProcessSpyRecorder, policy: GpgPolicy) -> GpgSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    GpgClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_gpg(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: GpgPolicy,
) -> MemoryGpgClient {
    GpgClient::new(double, policy)
}
