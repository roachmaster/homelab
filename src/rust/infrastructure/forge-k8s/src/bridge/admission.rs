//! Admission policy for authenticated Forge K3s operations.

use super::{
    K8sBridgeContext, K8sCallerContext, EPHEMERAL_SMOKE_PREFIX, ROUTE_BASE_IMAGE_BUILD,
    ROUTE_BASE_IMAGE_IMPORT, ROUTE_HELM_INSTALL_CLI, ROUTE_HELM_UNINSTALL,
    ROUTE_HELM_UPGRADE_INSTALL, ROUTE_K3S_INSTALL, ROUTE_K3S_LIVE_SMOKE, ROUTE_K3S_NAMESPACES,
    ROUTE_MAC_NODE_VALIDATE_CONFIG, ROUTE_MCP_VERIFY_SECRET, ROUTE_POSTGRES_HOST_CLIENTS_STOP,
    ROUTE_POSTGRES_HOST_FENCE, ROUTE_POSTGRES_HOST_MIGRATE, ROUTE_POSTGRES_INSTALL,
    ROUTE_POSTGRES_MANAGER_CLEAN, ROUTE_POSTGRES_MANAGER_CREDENTIALS, ROUTE_POSTGRES_PLAN,
    ROUTE_POSTGRES_SCHEMA_APPLY, ROUTE_POSTGRES_SQL, ROUTE_REMOVE_FIXTURE,
    ROUTE_RUNTIME_RELEASE_PROMOTE, ROUTE_RUNTIME_RELEASE_STAGE, ROUTE_RUNTIME_RELEASE_VERIFY_CI,
    ROUTE_TCP_FORWARD_APPLY, ROUTE_TUNNEL_APPLY,
};
use crate::config::K8sConfig;
use crate::helm::postgres::POSTGRES_NAMESPACE;
use crate::mac_node::DEFAULT_MAC_EGRESS_NAMESPACE;
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Header};

/// Admission policy enforcing authentication, namespace allowlist, and mutation authority
/// before the handler calls a port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct K8sAdmissionPolicy {
    pub allowed_namespaces: Vec<String>,
}

impl K8sAdmissionPolicy {
    pub fn from_config(config: &K8sConfig) -> Self {
        Self {
            allowed_namespaces: config.helm.allowed_namespaces.clone(),
        }
    }

    fn namespace_permitted(&self, ns: &str, context: &K8sCallerContext, route: &str) -> bool {
        if route == ROUTE_K3S_LIVE_SMOKE
            && context.allow_ephemeral_smoke_namespace
            && ns.starts_with(EPHEMERAL_SMOKE_PREFIX)
        {
            return true;
        }
        self.allowed_namespaces.iter().any(|allowed| allowed == ns)
    }
}

impl<K, H, P> AdmissionPolicy<K8sBridgeContext<K, H, P>> for K8sAdmissionPolicy {
    fn admit(
        &self,
        header: &Header,
        context: &K8sBridgeContext<K, H, P>,
    ) -> Result<(), AdmissionDenied> {
        let caller = &context.caller;
        if !caller.authenticated {
            return Err(AdmissionDenied);
        }
        let dest = header.route().destination();
        if dest == ROUTE_MAC_NODE_VALIDATE_CONFIG {
            return if caller.target_namespace.is_none()
                || caller.target_namespace.as_deref() == Some(DEFAULT_MAC_EGRESS_NAMESPACE)
            {
                Ok(())
            } else {
                Err(AdmissionDenied)
            };
        }
        if dest == super::ROUTE_AGENT_SMOKE_CHECK
            && caller.target_namespace.as_deref() != Some(crate::agent_smoke::NAMESPACE)
        {
            return Err(AdmissionDenied);
        }
        if dest == super::ROUTE_ORCHESTRATOR_DLQ_LIST {
            return if caller.target_namespace.as_deref() == Some(crate::jetstream::NAMESPACE)
                && context
                    .state
                    .config
                    .k3s
                    .allowed_namespaces
                    .iter()
                    .any(|ns| ns == crate::jetstream::NAMESPACE)
            {
                Ok(())
            } else {
                Err(AdmissionDenied)
            };
        }
        if dest == super::ROUTE_JETSTREAM_CONFIGURE {
            return if caller.allow_mutation
                && caller.target_namespace.as_deref() == Some(crate::jetstream::NAMESPACE)
                && context
                    .state
                    .config
                    .k3s
                    .allowed_namespaces
                    .iter()
                    .any(|ns| ns == crate::jetstream::NAMESPACE)
            {
                Ok(())
            } else {
                Err(AdmissionDenied)
            };
        }
        if matches!(
            dest,
            ROUTE_POSTGRES_HOST_CLIENTS_STOP
                | super::ROUTE_HOST_SERVICE_CONTROL
                | ROUTE_POSTGRES_HOST_MIGRATE
                | ROUTE_POSTGRES_HOST_FENCE
                | ROUTE_TCP_FORWARD_APPLY
                | ROUTE_RUNTIME_RELEASE_PROMOTE
                | ROUTE_RUNTIME_RELEASE_STAGE
                | ROUTE_RUNTIME_RELEASE_VERIFY_CI
        ) {
            return if caller.allow_mutation && caller.target_namespace.is_none() {
                Ok(())
            } else {
                Err(AdmissionDenied)
            };
        }
        if dest == ROUTE_POSTGRES_MANAGER_CREDENTIALS
            && (caller.target_namespace.as_deref() != Some(POSTGRES_NAMESPACE)
                || !context
                    .state
                    .config
                    .k3s
                    .allowed_namespaces
                    .iter()
                    .any(|ns| ns == POSTGRES_NAMESPACE))
        {
            return Err(AdmissionDenied);
        }
        if matches!(
            dest,
            ROUTE_POSTGRES_SQL | ROUTE_POSTGRES_SCHEMA_APPLY | ROUTE_POSTGRES_MANAGER_CLEAN
        ) {
            return if caller.allow_mutation
                && caller.target_namespace.as_deref() == Some(POSTGRES_NAMESPACE)
                && context
                    .state
                    .config
                    .k3s
                    .allowed_namespaces
                    .iter()
                    .any(|ns| ns == POSTGRES_NAMESPACE)
            {
                Ok(())
            } else {
                Err(AdmissionDenied)
            };
        }
        if dest == ROUTE_POSTGRES_INSTALL
            && caller.target_namespace.as_deref() != Some(POSTGRES_NAMESPACE)
        {
            return Err(AdmissionDenied);
        }
        if dest == ROUTE_POSTGRES_PLAN
            && caller
                .target_namespace
                .as_deref()
                .is_some_and(|ns| ns != POSTGRES_NAMESPACE)
        {
            return Err(AdmissionDenied);
        }
        let is_mutating = matches!(
            dest,
            ROUTE_K3S_NAMESPACES
                | ROUTE_K3S_INSTALL
                | ROUTE_BASE_IMAGE_BUILD
                | ROUTE_BASE_IMAGE_IMPORT
                | ROUTE_REMOVE_FIXTURE
                | ROUTE_MCP_VERIFY_SECRET
                | ROUTE_TUNNEL_APPLY
                | ROUTE_HELM_INSTALL_CLI
                | ROUTE_POSTGRES_INSTALL
                | ROUTE_HELM_UPGRADE_INSTALL
                | ROUTE_HELM_UNINSTALL
                | ROUTE_K3S_LIVE_SMOKE
        );
        if is_mutating
            && !caller.allow_mutation
            && !(dest == ROUTE_HELM_UPGRADE_INSTALL && caller.allow_dry_run_only)
        {
            return Err(AdmissionDenied);
        }
        if let Some(ns) = &caller.target_namespace {
            if !self.namespace_permitted(ns, caller, dest) {
                return Err(AdmissionDenied);
            }
        }
        Ok(())
    }
}
