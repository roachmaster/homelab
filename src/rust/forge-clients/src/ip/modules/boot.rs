//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `ip`.

use super::super::{IP_BINDING, IP_GROUP_ID};
use super::client::{IpClient, IpPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type IpSpyClient<C = SystemProcessClient> = IpClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryIpClient = IpClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct IpFactory<P = SystemProcessClient> {
    client: P,
    policy: IpPolicy,
}

impl<P> IpFactory<P> {
    pub fn new(client: P, policy: IpPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<IpClient<P>> for IpFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<IpClient<P>, Self::Error> {
        Ok(IpClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: IpPolicy,
) -> Result<PreparedGroup<IpFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: IpPolicy,
) -> Result<PreparedGroup<IpFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        IP_GROUP_ID,
        &[IP_BINDING],
        &[],
        IpFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_ip<C>(inner: C, recorder: ProcessSpyRecorder, policy: IpPolicy) -> IpSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    IpClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_ip(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: IpPolicy,
) -> MemoryIpClient {
    IpClient::new(double, policy)
}
