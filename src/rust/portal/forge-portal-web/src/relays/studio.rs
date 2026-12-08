//! Adapts Portal's node grants and errors to the Studio loopback relay.
//! The `studio-mount` feature selects `forge-studio/relay` for native dispatch.

use crate::{service::Rejection, HostError, NodeConfig};
use forge_core::ingress::Header;
use forge_core::provider::Factory;
use forge_studio::relay::{
    ProjectGrant, RelayRejection, StudioRelay as CoreStudioRelay,
    StudioRelayFactory as CoreStudioRelayFactory,
};
use hyper::body::Bytes;
use std::time::Instant;

pub use forge_studio::relay::{is_destination, StudioConfig};

pub(crate) struct StudioRelay(CoreStudioRelay);

#[derive(Clone)]
pub(crate) struct StudioRelayFactory(CoreStudioRelayFactory);

impl StudioRelayFactory {
    pub(crate) fn from_config(config: StudioConfig) -> Self {
        Self(CoreStudioRelayFactory::from_config(config))
    }
}

impl Factory<StudioRelay> for StudioRelayFactory {
    type Error = HostError;

    fn create(&self) -> Result<StudioRelay, HostError> {
        self.0.create().map(StudioRelay).map_err(HostError::from)
    }
}

impl StudioRelay {
    pub(crate) fn dispatch(
        &self,
        header: &Header,
        body: &[u8],
        nodes: &[NodeConfig],
        deadline: Instant,
    ) -> Result<(u16, Bytes), Rejection> {
        let grants: Vec<ProjectGrant<'_>> = nodes
            .iter()
            .map(|node| ProjectGrant {
                node: &node.key,
                projects: &node.projects,
            })
            .collect();
        let (status, payload) = self
            .0
            .dispatch(header, body, &grants, deadline)
            .map_err(map_rejection)?;
        Ok((status, Bytes::from(payload)))
    }
}

fn map_rejection(rejection: RelayRejection) -> Rejection {
    match rejection {
        RelayRejection::Invalid => Rejection::Invalid,
        RelayRejection::Denied => Rejection::Denied,
        RelayRejection::Limit => Rejection::Limit,
        RelayRejection::Unavailable => Rejection::Unavailable,
    }
}
