//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `rustc`.

use super::super::{RUSTC_BINDING, RUSTC_GROUP_ID};
use super::client::{RustcClient, RustcPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type RustcSpyClient<C = SystemProcessClient> = RustcClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryRustcClient = RustcClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct RustcFactory<P = SystemProcessClient> {
    client: P,
    policy: RustcPolicy,
}

impl<P> RustcFactory<P> {
    pub fn new(client: P, policy: RustcPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<RustcClient<P>> for RustcFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<RustcClient<P>, Self::Error> {
        Ok(RustcClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: RustcPolicy,
) -> Result<PreparedGroup<RustcFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: RustcPolicy,
) -> Result<PreparedGroup<RustcFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        RUSTC_GROUP_ID,
        &[RUSTC_BINDING],
        &[],
        RustcFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_rustc<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: RustcPolicy,
) -> RustcSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    RustcClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_rustc(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: RustcPolicy,
) -> MemoryRustcClient {
    RustcClient::new(double, policy)
}
