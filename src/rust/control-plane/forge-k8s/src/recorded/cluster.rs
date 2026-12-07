//! Shared stateful cluster double and the constructors for its recorded clients.

use super::helm::RecordedHelmClient;
use super::http::RecordedHttpProbeClient;
use super::k3s::RecordedK3sClient;
use super::state::ClusterState;
use std::sync::{Arc, Mutex};

/// Shared stateful cluster double modelling Mission Control's k3s/Helm runtime in memory.
#[derive(Clone, Debug, Default)]
pub struct RecordedLiveSmokeCluster {
    state: Arc<Mutex<ClusterState>>,
}

impl RecordedLiveSmokeCluster {
    /// Create a healthy cluster seeded with the Mission Control `mission-control` node and system namespaces.
    pub fn new() -> Self {
        Self::default()
    }

    /// Return an `IoClient` double for `K3sRequest`.
    pub fn k3s(&self) -> RecordedK3sClient {
        RecordedK3sClient {
            state: Arc::clone(&self.state),
        }
    }

    /// Return an `IoClient` double for `HelmRequest`.
    pub fn helm(&self) -> RecordedHelmClient {
        RecordedHelmClient {
            state: Arc::clone(&self.state),
        }
    }

    /// Return an `IoClient` double for `HttpProbeRequest`.
    pub fn http(&self) -> RecordedHttpProbeClient {
        RecordedHttpProbeClient {
            state: Arc::clone(&self.state),
        }
    }

    /// Override node readiness (`kubectl get nodes -o json`).
    pub fn set_node_ready(&self, ready: bool) {
        self.state.lock().expect("cluster lock").node_ready = ready;
    }

    /// Fault toggle: cause `HelmRequest::Lint` to fail with exit code 1.
    pub fn set_fail_helm_lint(&self, fail: bool) {
        self.state.lock().expect("cluster lock").fail_helm_lint = fail;
    }

    /// Fault toggle: emit mutable `:latest` image ref in `HelmRequest::Template`.
    pub fn set_fail_template_latest_tag(&self, fail: bool) {
        self.state
            .lock()
            .expect("cluster lock")
            .fail_template_latest_tag = fail;
    }

    /// Fault toggle: cause `K3sRequest::KubectlWait` to time out and mark pods pending.
    pub fn set_fail_deployment_wait(&self, fail: bool) {
        self.state
            .lock()
            .expect("cluster lock")
            .fail_deployment_wait = fail;
    }

    /// Fault toggle: cause `GET /healthz` to return HTTP 503.
    pub fn set_fail_healthz(&self, fail: bool) {
        self.state.lock().expect("cluster lock").fail_healthz = fail;
    }

    /// Fault toggle: cause `GET /readyz` to return HTTP 503.
    pub fn set_fail_readyz(&self, fail: bool) {
        self.state.lock().expect("cluster lock").fail_readyz = fail;
    }

    /// Fault toggle: cause `GET /hello` to return degraded `"status":"error"` JSON.
    pub fn set_fail_hello(&self, fail: bool) {
        self.state.lock().expect("cluster lock").fail_hello = fail;
    }

    /// Fault toggle: cause `K3sRequest::KubectlDeleteNamespace` to fail with exit code 1.
    pub fn set_fail_cleanup_delete_namespace(&self, fail: bool) {
        self.state
            .lock()
            .expect("cluster lock")
            .fail_cleanup_delete_namespace = fail;
    }

    /// Snapshot of currently present namespaces in the in-memory cluster.
    pub fn namespaces(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("cluster lock")
            .namespaces
            .iter()
            .cloned()
            .collect()
    }

    /// Check whether `(namespace, release)` is currently installed.
    pub fn has_release(&self, namespace: &str, release: &str) -> bool {
        self.state
            .lock()
            .expect("cluster lock")
            .releases
            .contains_key(&(namespace.to_string(), release.to_string()))
    }

    /// Ordered trace of operations observed across K3s, Helm, and HTTP ports.
    pub fn events(&self) -> Vec<String> {
        self.state.lock().expect("cluster lock").events.clone()
    }
}
