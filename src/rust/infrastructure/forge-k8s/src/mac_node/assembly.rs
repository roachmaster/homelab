//! Effect-free `PreparedGroup` bootstrap registrar and `Factory` recipes for `forge_k8s::mac_node`.

use super::config::MacNodeConfig;
use super::kube_api::TlsMacKubeClient;
use super::port::{MacClock, MacKubeRequest, MacKubeResponse, SystemMacClock};
use super::server::MacNodeServer;
use crate::error::K8sError;
use forge_clients::fs::{FsOps, FS_BINDING};
use forge_clients::process::{ProcessOps, PROCESS_BINDING};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::fmt;
use std::sync::Arc;

pub const MAC_NODE_GROUP_ID: &str = "forge.k8s.mac_node";
pub const MAC_KUBE_CLIENT_BINDING: &str = "forge.k8s.mac_kube_client";
pub const MAC_NODE_SERVER_BINDING: &str = "forge.k8s.mac_node_server";

/// Lazy recipe capturing validated [`MacNodeConfig`] before binding `FsOps` after freeze.
#[derive(Clone, Debug)]
pub struct MacKubeClientRecipe {
    config: MacNodeConfig,
}

impl MacKubeClientRecipe {
    pub fn config(&self) -> &MacNodeConfig {
        &self.config
    }

    pub fn bind(&self, host_fs: Arc<dyn FsOps>) -> MacKubeClientFactory {
        MacKubeClientFactory {
            config: self.config.clone(),
            host_fs,
        }
    }
}

/// Repeatable `Factory` constructing [`TlsMacKubeClient`] after `Registry::freeze()`.
#[derive(Clone)]
pub struct MacKubeClientFactory {
    config: MacNodeConfig,
    host_fs: Arc<dyn FsOps>,
}

impl fmt::Debug for MacKubeClientFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacKubeClientFactory")
            .field("node_name", &self.config.node_name)
            .field("api_server_url", &self.config.api_server_url)
            .finish_non_exhaustive()
    }
}

impl Factory<TlsMacKubeClient> for MacKubeClientFactory {
    type Error = K8sError;

    fn create(&self) -> Result<TlsMacKubeClient, Self::Error> {
        TlsMacKubeClient::from_config(self.config.clone(), Arc::clone(&self.host_fs))
    }
}

/// Lazy recipe staging [`MacNodeServer`] construction over any `MacKubeRequest` `IoClient` core.
#[derive(Clone, Debug)]
pub struct MacNodeServerRecipe {
    config: MacNodeConfig,
}

impl MacNodeServerRecipe {
    pub fn config(&self) -> &MacNodeConfig {
        &self.config
    }

    pub fn bind<K>(
        &self,
        kube: K,
        proc: Arc<dyn ProcessOps>,
        outbox_fs: Arc<dyn FsOps>,
        host_fs: Arc<dyn FsOps>,
    ) -> MacNodeServerFactory<K> {
        MacNodeServerFactory {
            config: self.config.clone(),
            kube,
            proc,
            outbox_fs,
            host_fs,
            clock: Arc::new(SystemMacClock),
        }
    }
}

/// Repeatable `Factory` constructing [`MacNodeServer<K>`] from validated startup config and ports.
#[derive(Clone)]
pub struct MacNodeServerFactory<K> {
    config: MacNodeConfig,
    kube: K,
    proc: Arc<dyn ProcessOps>,
    outbox_fs: Arc<dyn FsOps>,
    host_fs: Arc<dyn FsOps>,
    clock: Arc<dyn MacClock>,
}

impl<K> MacNodeServerFactory<K> {
    pub fn with_clock(mut self, clock: Arc<dyn MacClock>) -> Self {
        self.clock = clock;
        self
    }
}

impl<K> fmt::Debug for MacNodeServerFactory<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacNodeServerFactory")
            .field("node_name", &self.config.node_name)
            .field("outbox_dir", &self.config.resolved_outbox_dir())
            .finish_non_exhaustive()
    }
}

impl<K> Factory<MacNodeServer<K>> for MacNodeServerFactory<K>
where
    K: IoClient<Request = MacKubeRequest, Response = MacKubeResponse, Error = K8sError> + Clone,
{
    type Error = K8sError;

    fn create(&self) -> Result<MacNodeServer<K>, Self::Error> {
        self.config.validate()?;
        Ok(MacNodeServer::with_clock(
            self.config.clone(),
            self.kube.clone(),
            Arc::clone(&self.proc),
            Arc::clone(&self.outbox_fs),
            Arc::clone(&self.host_fs),
            Arc::clone(&self.clock),
        ))
    }
}

/// Staged factory group returned by [`register_mac_node`].
#[derive(Clone, Debug)]
pub struct MacNodeFactories {
    pub config: MacNodeConfig,
    pub kube: MacKubeClientRecipe,
    pub server: MacNodeServerRecipe,
}

/// Effect-free registrar validating [`MacNodeConfig`] and staging `forge.k8s.mac_node` recipes.
///
/// Requires both [`PROCESS_BINDING`] and [`FS_BINDING`] from `forge-clients` so missing
/// process or filesystem provisioning fails at `bootstrap::Registry::freeze()` before any I/O.
pub fn register_mac_node(
    config: MacNodeConfig,
) -> Result<PreparedGroup<MacNodeFactories>, K8sError> {
    config.validate()?;
    let kube = MacKubeClientRecipe {
        config: config.clone(),
    };
    let server = MacNodeServerRecipe {
        config: config.clone(),
    };
    PreparedGroup::new(
        MAC_NODE_GROUP_ID,
        &[MAC_KUBE_CLIENT_BINDING, MAC_NODE_SERVER_BINDING],
        &[PROCESS_BINDING, FS_BINDING],
        MacNodeFactories {
            config,
            kube,
            server,
        },
    )
    .map_err(K8sError::Registration)
}
