//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `pg`.

use super::super::{PG_BINDING, PG_GROUP_ID};
use super::client::{PgClient, PgPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type PgSpyClient<C = SystemProcessClient> = PgClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryPgClient = PgClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct PgFactory<P = SystemProcessClient> {
    client: P,
    policy: PgPolicy,
}

impl<P> PgFactory<P> {
    pub fn new(client: P, policy: PgPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<PgClient<P>> for PgFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<PgClient<P>, Self::Error> {
        Ok(PgClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: PgPolicy,
) -> Result<PreparedGroup<PgFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: PgPolicy,
) -> Result<PreparedGroup<PgFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        PG_GROUP_ID,
        &[PG_BINDING],
        &[],
        PgFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_pg<C>(inner: C, recorder: ProcessSpyRecorder, policy: PgPolicy) -> PgSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    PgClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_pg(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: PgPolicy,
) -> MemoryPgClient {
    PgClient::new(double, policy)
}
