//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `python`.

use super::super::{PYTHON_BINDING, PYTHON_GROUP_ID};
use super::client::{PythonClient, PythonPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type PythonSpyClient<C = SystemProcessClient> = PythonClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryPythonClient = PythonClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct PythonFactory<P = SystemProcessClient> {
    client: P,
    policy: PythonPolicy,
}

impl<P> PythonFactory<P> {
    pub fn new(client: P, policy: PythonPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<PythonClient<P>> for PythonFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<PythonClient<P>, Self::Error> {
        Ok(PythonClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: PythonPolicy,
) -> Result<PreparedGroup<PythonFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: PythonPolicy,
) -> Result<PreparedGroup<PythonFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        PYTHON_GROUP_ID,
        &[PYTHON_BINDING],
        &[],
        PythonFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_python<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: PythonPolicy,
) -> PythonSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    PythonClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_python(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: PythonPolicy,
) -> MemoryPythonClient {
    PythonClient::new(double, policy)
}
