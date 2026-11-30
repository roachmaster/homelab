//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `gh`.

use super::super::{GH_BINDING, GH_GROUP_ID};
use super::client::{GhClient, GhPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type GhSpyClient<C = SystemProcessClient> = GhClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryGhClient = GhClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct GhFactory<P = SystemProcessClient> {
    client: P,
    policy: GhPolicy,
}

impl<P> GhFactory<P> {
    pub fn new(client: P, policy: GhPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<GhClient<P>> for GhFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<GhClient<P>, Self::Error> {
        Ok(GhClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: GhPolicy,
) -> Result<PreparedGroup<GhFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: GhPolicy,
) -> Result<PreparedGroup<GhFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        GH_GROUP_ID,
        &[GH_BINDING],
        &[],
        GhFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_gh<C>(inner: C, recorder: ProcessSpyRecorder, policy: GhPolicy) -> GhSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    GhClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_gh(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: GhPolicy,
) -> MemoryGhClient {
    GhClient::new(double, policy)
}
