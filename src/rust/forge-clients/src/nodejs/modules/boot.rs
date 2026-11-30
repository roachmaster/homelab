//! Standalone effect-free boot registrar, factory, spy, and memory helpers for `nodejs`.

use super::super::{NODEJS_BINDING, NODEJS_GROUP_ID};
use super::client::{NodeJsClient, NodeJsPolicy};
use crate::process::{
    self, spy_process, BootError, ProcessError, ProcessRequest, ProcessResponse,
    ProcessSpyIoClient, ProcessSpyRecorder, SystemProcessClient,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;

pub type NodeJsSpyClient<C = SystemProcessClient> = NodeJsClient<ProcessSpyIoClient<C>>;

#[cfg(any(test, feature = "test-doubles"))]
pub type MemoryNodeJsClient = NodeJsClient<crate::process::boot::memory::MemoryProcessClient>;

#[derive(Clone, Debug)]
pub struct NodeJsFactory<P = SystemProcessClient> {
    client: P,
    policy: NodeJsPolicy,
}

impl<P> NodeJsFactory<P> {
    pub fn new(client: P, policy: NodeJsPolicy) -> Self {
        Self { client, policy }
    }
}

impl<P: Clone> Factory<NodeJsClient<P>> for NodeJsFactory<P> {
    type Error = BootError;

    fn create(&self) -> Result<NodeJsClient<P>, Self::Error> {
        Ok(NodeJsClient::new(self.client.clone(), self.policy.clone()))
    }
}

pub fn register(
    process_config: process::Config,
    policy: NodeJsPolicy,
) -> Result<PreparedGroup<NodeJsFactory<SystemProcessClient>>, BootError> {
    process_config.validate()?;
    let client = SystemProcessClient::new(process_config.clone());
    register_with(process_config, client, policy)
}

pub fn register_with<P>(
    process_config: process::Config,
    client: P,
    policy: NodeJsPolicy,
) -> Result<PreparedGroup<NodeJsFactory<P>>, BootError> {
    process_config.validate()?;
    policy
        .validate(&process_config)
        .map_err(BootError::Configuration)?;
    PreparedGroup::new(
        NODEJS_GROUP_ID,
        &[NODEJS_BINDING],
        &[],
        NodeJsFactory::new(client, policy),
    )
    .map_err(BootError::Registration)
}

pub fn spy_nodejs<C>(
    inner: C,
    recorder: ProcessSpyRecorder,
    policy: NodeJsPolicy,
) -> NodeJsSpyClient<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    NodeJsClient::new(spy_process(inner, recorder), policy)
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn memory_nodejs(
    double: crate::process::boot::memory::MemoryProcessClient,
    policy: NodeJsPolicy,
) -> MemoryNodeJsClient {
    NodeJsClient::new(double, policy)
}
