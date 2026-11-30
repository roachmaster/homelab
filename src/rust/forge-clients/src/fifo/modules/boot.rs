//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `fifo`.

use super::super::{FIFO_BINDING, FIFO_GROUP_ID};
use super::client::{FifoClient, FifoPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type FifoSpyClient<C = SystemProcessClient> = FifoClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryFifoClient = FifoClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct FifoFactory<P = SystemProcessClient> {
    client: P,
    policy: FifoPolicy,
}

impl<P> FifoFactory<P> {
    pub fn new(client: P, policy: FifoPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<FifoClient<P>> for FifoFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<FifoClient<P>, Self::Error> {
        Ok(FifoClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: FifoPolicy,
) -> Result<PreparedGroup<FifoFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: FifoPolicy,
) -> Result<PreparedGroup<FifoFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        FIFO_GROUP_ID,
        &[FIFO_BINDING],
        &[],
        FifoFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_fifo<C>(inner: C, recorder: ProcessSpyRecorder, policy: FifoPolicy) -> FifoSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    FifoClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_fifo(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: FifoPolicy,
) -> MemoryFifoClient {
    FifoClient::new(double, policy)
}
