//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `rclone`.

use super::super::{RCLONE_BINDING, RCLONE_GROUP_ID};
use super::client::{RcloneClient, RclonePolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type RcloneSpyClient<C = SystemProcessClient> = RcloneClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryRcloneClient = RcloneClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct RcloneFactory<P = SystemProcessClient> {
    client: P,
    policy: RclonePolicy,
}

impl<P> RcloneFactory<P> {
    pub fn new(client: P, policy: RclonePolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<RcloneClient<P>> for RcloneFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<RcloneClient<P>, Self::Error> {
        Ok(RcloneClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: RclonePolicy,
) -> Result<PreparedGroup<RcloneFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: RclonePolicy,
) -> Result<PreparedGroup<RcloneFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        RCLONE_GROUP_ID,
        &[RCLONE_BINDING],
        &[],
        RcloneFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_rclone<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: RclonePolicy,
) -> RcloneSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    RcloneClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_rclone(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: RclonePolicy,
) -> MemoryRcloneClient {
    RcloneClient::new(double, policy)
}
