//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `trunk`.

use super::super::{TRUNK_BINDING, TRUNK_GROUP_ID};
use super::client::{TrunkClient, TrunkPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type TrunkSpyClient<C = SystemProcessClient> = TrunkClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryTrunkClient = TrunkClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct TrunkFactory<P = SystemProcessClient> {
    client: P,
    policy: TrunkPolicy,
}

impl<P> TrunkFactory<P> {
    pub fn new(client: P, policy: TrunkPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<TrunkClient<P>> for TrunkFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<TrunkClient<P>, Self::Error> {
        Ok(TrunkClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: TrunkPolicy,
) -> Result<PreparedGroup<TrunkFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: TrunkPolicy,
) -> Result<PreparedGroup<TrunkFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        TRUNK_GROUP_ID,
        &[TRUNK_BINDING],
        &[],
        TrunkFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_trunk<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: TrunkPolicy,
) -> TrunkSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    TrunkClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_trunk(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: TrunkPolicy,
) -> MemoryTrunkClient {
    TrunkClient::new(double, policy)
}
