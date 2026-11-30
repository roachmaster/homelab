//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `uname`.

use super::super::{UNAME_BINDING, UNAME_GROUP_ID};
use super::client::{UnameClient, UnamePolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type UnameSpyClient<C = SystemProcessClient> = UnameClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryUnameClient = UnameClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct UnameFactory<P = SystemProcessClient> {
    client: P,
    policy: UnamePolicy,
}

impl<P> UnameFactory<P> {
    pub fn new(client: P, policy: UnamePolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<UnameClient<P>> for UnameFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<UnameClient<P>, Self::Error> {
        Ok(UnameClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: UnamePolicy,
) -> Result<PreparedGroup<UnameFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: UnamePolicy,
) -> Result<PreparedGroup<UnameFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        UNAME_GROUP_ID,
        &[UNAME_BINDING],
        &[],
        UnameFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_uname<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: UnamePolicy,
) -> UnameSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    UnameClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_uname(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: UnamePolicy,
) -> MemoryUnameClient {
    UnameClient::new(double, policy)
}
