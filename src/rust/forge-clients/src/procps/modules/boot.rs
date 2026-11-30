//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `procps`.

use super::super::{PROCPS_BINDING, PROCPS_GROUP_ID};
use super::client::{ProcpsClient, ProcpsPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type ProcpsSpyClient<C = SystemProcessClient> = ProcpsClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryProcpsClient = ProcpsClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct ProcpsFactory<P = SystemProcessClient> {
    client: P,
    policy: ProcpsPolicy,
}

impl<P> ProcpsFactory<P> {
    pub fn new(client: P, policy: ProcpsPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<ProcpsClient<P>> for ProcpsFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<ProcpsClient<P>, Self::Error> {
        Ok(ProcpsClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: ProcpsPolicy,
) -> Result<PreparedGroup<ProcpsFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: ProcpsPolicy,
) -> Result<PreparedGroup<ProcpsFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        PROCPS_GROUP_ID,
        &[PROCPS_BINDING],
        &[],
        ProcpsFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_procps<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: ProcpsPolicy,
) -> ProcpsSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    ProcpsClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_procps(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: ProcpsPolicy,
) -> MemoryProcpsClient {
    ProcpsClient::new(double, policy)
}
