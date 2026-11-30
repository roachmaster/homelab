//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `cargo`.

use super::super::{CARGO_BINDING, CARGO_GROUP_ID};
use super::client::{CargoClient, CargoPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

/// Spy-wrapped [`CargoClient`].
pub type CargoSpyClient<C = SystemProcessClient> = CargoClient<ProcessSpyIoClient<C>>;

/// In-memory scripted [`CargoClient`] double (gated under `test-doubles`).
#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryCargoClient = CargoClient<crate::process::boot::memory::MemoryProcessClient>;

/// Repeatable [`Factory`] producing a [`CargoClient`] after `Registry::freeze()`.
#[derive(Clone, Debug)]
pub struct CargoFactory<P = SystemProcessClient> {
    client: P,
    policy: CargoPolicy,
}

impl<P> CargoFactory<P> {
    pub fn new(client: P, policy: CargoPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<CargoClient<P>> for CargoFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<CargoClient<P>, Self::Error> {
        Ok(CargoClient::new(self.client.clone(), self.policy.clone()))
    }
}

/// Effect-free registrar staging a production [`CargoClient`].
pub fn register(
    process_config: process::Config,
    policy: CargoPolicy,
) -> Result<PreparedGroup<CargoFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

/// Effect-free registrar staging a [`CargoClient`] backed by a caller-supplied process core.
pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: CargoPolicy,
) -> Result<PreparedGroup<CargoFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        CARGO_GROUP_ID,
        &[CARGO_BINDING],
        &[],
        CargoFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

/// Wrap `inner` in a transparent [`ProcessSpyIoClient`] for `cargo` invocations.
pub fn spy_cargo<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: CargoPolicy,
) -> CargoSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    CargoClient::new(spy_process(inner, recorder), policy)
}

/// Construct an in-memory scripted [`CargoClient`].
#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_cargo(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: CargoPolicy,
) -> MemoryCargoClient {
    CargoClient::new(double, policy)
}
