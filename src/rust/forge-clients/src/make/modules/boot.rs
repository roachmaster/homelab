//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `make`.

use super::super::{MAKE_BINDING, MAKE_GROUP_ID};
use super::client::{MakeClient, MakePolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type MakeSpyClient<C = SystemProcessClient> = MakeClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryMakeClient = MakeClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct MakeFactory<P = SystemProcessClient> {
    client: P,
    policy: MakePolicy,
}

impl<P> MakeFactory<P> {
    pub fn new(client: P, policy: MakePolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<MakeClient<P>> for MakeFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<MakeClient<P>, Self::Error> {
        Ok(MakeClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: MakePolicy,
) -> Result<PreparedGroup<MakeFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: MakePolicy,
) -> Result<PreparedGroup<MakeFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        MAKE_GROUP_ID,
        &[MAKE_BINDING],
        &[],
        MakeFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_make<C>(inner: C, recorder: ProcessSpyRecorder, policy: MakePolicy) -> MakeSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    MakeClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_make(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: MakePolicy,
) -> MemoryMakeClient {
    MakeClient::new(double, policy)
}
