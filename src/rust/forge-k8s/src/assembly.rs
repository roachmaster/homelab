//! Effect-free `PreparedGroup` bootstrap registration and typed `Factory` recipes for `forge-k8s`.

use crate::config::{HelmConfig, K3sConfig, K8sConfig};
use crate::error::K8sError;
use crate::port::{CliHelmClient, CliK3sClient};
use forge_clients::process::{ProcessOps, PROCESS_BINDING};
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::Factory;
use std::sync::Arc;

pub const GROUP_ID: &str = "forge.k8s";
pub const K3S_CLIENT_BINDING: &str = "forge.k8s.k3s_client";
pub const HELM_CLIENT_BINDING: &str = "forge.k8s.helm_client";

/// Lazy recipe capturing validated [`K3sConfig`] before binding `ProcessOps` after freeze.
#[derive(Clone, Debug)]
pub struct K3sClientRecipe {
    config: K3sConfig,
}

impl K3sClientRecipe {
    pub fn config(&self) -> &K3sConfig {
        &self.config
    }

    pub fn bind(&self, proc: Arc<dyn ProcessOps>) -> K3sClientFactory {
        K3sClientFactory {
            config: self.config.clone(),
            proc,
        }
    }
}

/// Repeatable `Factory` constructing [`CliK3sClient`] from validated startup config.
#[derive(Clone)]
pub struct K3sClientFactory {
    config: K3sConfig,
    proc: Arc<dyn ProcessOps>,
}

impl std::fmt::Debug for K3sClientFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("K3sClientFactory")
            .field("node_name", &self.config.node_name)
            .finish_non_exhaustive()
    }
}

impl Factory<CliK3sClient> for K3sClientFactory {
    type Error = K8sError;

    fn create(&self) -> Result<CliK3sClient, Self::Error> {
        Ok(CliK3sClient::new(
            self.config.clone(),
            Arc::clone(&self.proc),
        ))
    }
}

/// Lazy recipe capturing validated [`HelmConfig`] before binding `ProcessOps` after freeze.
#[derive(Clone, Debug)]
pub struct HelmClientRecipe {
    config: HelmConfig,
}

impl HelmClientRecipe {
    pub fn config(&self) -> &HelmConfig {
        &self.config
    }

    pub fn bind(&self, proc: Arc<dyn ProcessOps>) -> HelmClientFactory {
        HelmClientFactory {
            config: self.config.clone(),
            proc,
        }
    }
}

/// Repeatable `Factory` constructing [`CliHelmClient`] from validated startup config.
#[derive(Clone)]
pub struct HelmClientFactory {
    config: HelmConfig,
    proc: Arc<dyn ProcessOps>,
}

impl std::fmt::Debug for HelmClientFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelmClientFactory")
            .field("chart_root", &self.config.chart_root)
            .finish_non_exhaustive()
    }
}

impl Factory<CliHelmClient> for HelmClientFactory {
    type Error = K8sError;

    fn create(&self) -> Result<CliHelmClient, Self::Error> {
        Ok(CliHelmClient::new(
            self.config.clone(),
            Arc::clone(&self.proc),
        ))
    }
}

/// Staged factory recipes returned by [`register`].
#[derive(Clone, Debug)]
pub struct K8sFactories {
    pub config: K8sConfig,
    pub k3s: K3sClientRecipe,
    pub helm: HelmClientRecipe,
}

/// Effect-free registrar validating `K8sConfig` and staging `forge.k8s.*` recipes.
///
/// Requires [`PROCESS_BINDING`] from `forge-clients` to already be registered so
/// missing process provisioning fails at `bootstrap::Registry::freeze()`.
pub fn register(config: K8sConfig) -> Result<PreparedGroup<K8sFactories>, K8sError> {
    config.validate()?;
    let k3s = K3sClientRecipe {
        config: config.k3s.clone(),
    };
    let helm = HelmClientRecipe {
        config: config.helm.clone(),
    };
    PreparedGroup::new(
        GROUP_ID,
        &[K3S_CLIENT_BINDING, HELM_CLIENT_BINDING],
        &[PROCESS_BINDING],
        K8sFactories { config, k3s, helm },
    )
    .map_err(K8sError::Registration)
}
