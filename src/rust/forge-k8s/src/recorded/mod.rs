//! Recorded stateful in-memory doubles for `K3sRequest`, `HelmRequest`, and `HttpProbeRequest`.
//!
//! Backed by sanitized Mission Control fixtures (`k3s v1.37.2+k3s1`, `Helm v4.3.0`,
//! `forge-hello-service` manifests, and `/healthz` + `/readyz` + `/hello` payloads) so
//! `LiveK3sSmokeTask`, `HelmServiceHealthTask`, and `HelmContractCheckTask` execute their
//! full end-to-end lifecycle completely in memory in CI without cluster or network access.

pub mod fixtures;

use crate::error::K8sError;
use crate::port::{
    HelmRequest, HelmResponse, HttpProbeRequest, HttpProbeResponse, K3sRequest, K3sResponse,
};
use fixtures::{
    recorded_configmaps_json, recorded_deployments_json, recorded_endpoints_json,
    recorded_helm_status_json, recorded_helm_template_yaml, recorded_namespaces_json,
    recorded_nodes_json, recorded_pods_json, recorded_services_json, RECORDED_HEALTHZ_BODY,
    RECORDED_HELLO_BODY, RECORDED_HELM_VERSION_OUTPUT, RECORDED_IMAGE_DIGEST,
    RECORDED_K3S_VERSION_OUTPUT, RECORDED_KUBECTL_VERSION_JSON, RECORDED_READYZ_BODY,
};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
struct RecordedRelease {
    release: String,
    namespace: String,
    ready: bool,
    image_ref: String,
}

#[derive(Clone, Debug)]
struct ClusterState {
    node_ready: bool,
    namespaces: BTreeSet<String>,
    releases: BTreeMap<(String, String), RecordedRelease>,
    fail_helm_lint: bool,
    fail_template_latest_tag: bool,
    fail_deployment_wait: bool,
    fail_healthz: bool,
    fail_readyz: bool,
    fail_hello: bool,
    fail_cleanup_delete_namespace: bool,
    events: Vec<String>,
}

impl Default for ClusterState {
    fn default() -> Self {
        let namespaces = ["default", "kube-node-lease", "kube-public", "kube-system"]
            .into_iter()
            .map(String::from)
            .collect();
        Self {
            node_ready: true,
            namespaces,
            releases: BTreeMap::new(),
            fail_helm_lint: false,
            fail_template_latest_tag: false,
            fail_deployment_wait: false,
            fail_healthz: false,
            fail_readyz: false,
            fail_hello: false,
            fail_cleanup_delete_namespace: false,
            events: Vec::new(),
        }
    }
}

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

/// Recorded in-memory `K3sRequest` `IoClient` backed by `RecordedLiveSmokeCluster`.
#[derive(Clone, Debug)]
pub struct RecordedK3sClient {
    state: Arc<Mutex<ClusterState>>,
}

/// Recorded in-memory `HelmRequest` `IoClient` backed by `RecordedLiveSmokeCluster`.
#[derive(Clone, Debug)]
pub struct RecordedHelmClient {
    state: Arc<Mutex<ClusterState>>,
}

/// Recorded in-memory `HttpProbeRequest` `IoClient` backed by `RecordedLiveSmokeCluster`.
#[derive(Clone, Debug)]
pub struct RecordedHttpProbeClient {
    state: Arc<Mutex<ClusterState>>,
}

fn ok_k3s(stdout: impl Into<Vec<u8>>) -> K3sResponse {
    K3sResponse {
        exit_code: 0,
        stdout: stdout.into(),
        stderr: String::new(),
    }
}

fn err_k3s(stderr: impl Into<String>) -> K3sResponse {
    K3sResponse {
        exit_code: 1,
        stdout: Vec::new(),
        stderr: stderr.into(),
    }
}

fn resolve_image_ref(set_values: &BTreeMap<String, String>, force_latest: bool) -> String {
    if force_latest {
        return "localhost/forge-hello-service:latest".to_string();
    }
    if let Some(tag) = set_values.get("image.tag") {
        if !tag.trim().is_empty() {
            return format!("localhost/forge-hello-service:{tag}");
        }
    }
    let digest = set_values
        .get("image.digest")
        .filter(|d| !d.trim().is_empty())
        .map(String::as_str)
        .unwrap_or(RECORDED_IMAGE_DIGEST);
    format!("localhost/forge-hello-service@{digest}")
}

fn instance_filter(selector: Option<&str>) -> Option<&str> {
    let raw = selector?;
    for part in raw.split(',') {
        if let Some(val) = part.trim().strip_prefix("app.kubernetes.io/instance=") {
            return Some(val);
        }
    }
    None
}

fn matching_releases<'a>(
    state: &'a ClusterState,
    namespace: Option<&str>,
    selector: Option<&str>,
) -> Vec<(&'a str, &'a str, bool)> {
    let instance = instance_filter(selector);
    state
        .releases
        .values()
        .filter(|r| namespace.is_none_or(|ns| r.namespace == ns))
        .filter(|r| instance.is_none_or(|inst| r.release == inst))
        .map(|r| (r.release.as_str(), r.namespace.as_str(), r.ready))
        .collect()
}

fn active_image_ref<'a>(state: &'a ClusterState, matched: &[(&str, &str, bool)]) -> &'a str {
    matched
        .first()
        .and_then(|(rel, ns, _)| {
            state
                .releases
                .get(&((*ns).to_string(), (*rel).to_string()))
                .map(|r| r.image_ref.as_str())
        })
        .unwrap_or("localhost/forge-hello-service@sha256:a0f5ac05833d1ba7c0bfd037345952a8ac7d0c97733a45e59047e37525a7e24b")
}

impl IoClient for RecordedK3sClient {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut st = self.state.lock().expect("cluster lock");
        match req {
            K3sRequest::Hostname => Ok(ok_k3s("mission-control\n")),
            K3sRequest::K3sVersion => Ok(ok_k3s(RECORDED_K3S_VERSION_OUTPUT)),
            K3sRequest::KubectlVersion => Ok(ok_k3s(RECORDED_KUBECTL_VERSION_JSON)),
            K3sRequest::KubectlCurrentContext => {
                st.events.push("k3s:current-context".into());
                Ok(ok_k3s("default\n"))
            }
            K3sRequest::KubectlCreateNamespace {
                namespace,
                dry_run_client,
            } => {
                st.events.push(format!(
                    "k3s:create-namespace:{namespace}:dry={dry_run_client}"
                ));
                if st.namespaces.contains(&namespace) {
                    return Ok(err_k3s(format!(
                        "Error from server (AlreadyExists): namespaces \"{namespace}\" already exists"
                    )));
                }
                if !dry_run_client {
                    st.namespaces.insert(namespace.clone());
                }
                Ok(ok_k3s(format!("namespace/{namespace} created\n")))
            }
            K3sRequest::KubectlDeleteNamespace { namespace, .. } => {
                st.events.push(format!("k3s:delete-namespace:{namespace}"));
                if st.fail_cleanup_delete_namespace {
                    return Ok(err_k3s(format!(
                        "error: timed out deleting namespace \"{namespace}\""
                    )));
                }
                if !st.namespaces.remove(&namespace) {
                    return Ok(err_k3s(format!(
                        "Error from server (NotFound): namespaces \"{namespace}\" not found"
                    )));
                }
                st.releases.retain(|(ns, _), _| ns != &namespace);
                Ok(ok_k3s(format!("namespace \"{namespace}\" deleted\n")))
            }
            K3sRequest::KubectlWait {
                namespace,
                target,
                condition,
                ..
            } => {
                st.events
                    .push(format!("k3s:wait:{namespace}:{target}:{condition}"));
                if !st.namespaces.contains(&namespace) {
                    return Ok(err_k3s(format!(
                        "Error from server (NotFound): namespaces \"{namespace}\" not found"
                    )));
                }
                if st.fail_deployment_wait {
                    for rel in st
                        .releases
                        .values_mut()
                        .filter(|r| r.namespace == namespace)
                    {
                        rel.ready = false;
                    }
                    return Ok(err_k3s(format!(
                        "error: timed out waiting for the condition on {target}"
                    )));
                }
                let expected = st.releases.values().any(|r| {
                    r.namespace == namespace
                        && target == format!("deployment/{}-forge-hello", r.release)
                });
                if !expected || !condition.contains("Available") {
                    return Ok(err_k3s(format!(
                        "Error from server (NotFound): deployments.apps \"{target}\" not found"
                    )));
                }
                Ok(ok_k3s(format!("{target} condition met\n")))
            }
            K3sRequest::KubectlGet {
                resource,
                namespace,
                all_namespaces,
                selector,
                ..
            } => {
                st.events.push(format!(
                    "k3s:get:{resource}:{}",
                    namespace.as_deref().unwrap_or("*")
                ));
                let ns_filter = if all_namespaces {
                    None
                } else {
                    namespace.as_deref()
                };
                let body = match resource.as_str() {
                    "nodes" => recorded_nodes_json(st.node_ready),
                    "namespaces" => recorded_namespaces_json(st.namespaces.iter().cloned()),
                    "deployments" => {
                        let matched = matching_releases(&st, ns_filter, selector.as_deref());
                        recorded_deployments_json(&matched)
                    }
                    "pods" => {
                        let matched = matching_releases(&st, ns_filter, selector.as_deref());
                        recorded_pods_json(&matched)
                    }
                    "services" => {
                        let matched = matching_releases(&st, ns_filter, selector.as_deref());
                        recorded_services_json(&matched)
                    }
                    "endpoints" => {
                        let matched = matching_releases(&st, ns_filter, selector.as_deref());
                        recorded_endpoints_json(&matched)
                    }
                    "configmaps" => {
                        let matched = matching_releases(&st, ns_filter, selector.as_deref());
                        let image_ref = active_image_ref(&st, &matched);
                        recorded_configmaps_json(&matched, image_ref)
                    }
                    other => {
                        return Ok(err_k3s(format!(
                            "error: the server doesn't have a resource type \"{other}\""
                        )));
                    }
                };
                Ok(ok_k3s(body))
            }
            other => Err(K8sError::CommandFailed {
                command: format!("recorded k3s unsupported request: {other:?}"),
                exit_code: 1,
                stderr: "request variant is not simulated by RecordedK3sClient".into(),
            }),
        }
    }
}

impl IoClient for RecordedHelmClient {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;

    fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut st = self.state.lock().expect("cluster lock");
        match req {
            HelmRequest::RepoAdd { .. }
            | HelmRequest::SearchRepo { .. }
            | HelmRequest::Pull { .. }
            | HelmRequest::ShowValues { .. }
            | HelmRequest::Install { .. }
            | HelmRequest::RuntimeSmokeTemplate { .. }
            | HelmRequest::RuntimeSmokeUpgrade { .. } => Err(K8sError::Validation(
                "chart preparation is outside the recorded smoke fixture".into(),
            )),
            HelmRequest::Version => Ok(HelmResponse {
                exit_code: 0,
                stdout: RECORDED_HELM_VERSION_OUTPUT.to_string(),
                stderr: String::new(),
            }),
            HelmRequest::Lint { chart_dir, .. } => {
                st.events.push(format!("helm:lint:{}", chart_dir.display()));
                if st.fail_helm_lint {
                    return Ok(HelmResponse {
                        exit_code: 1,
                        stdout: String::new(),
                        stderr: "Error: recorded helm lint fault".into(),
                    });
                }
                Ok(HelmResponse {
                    exit_code: 0,
                    stdout: "==> Linting chart\n[INFO] Chart.yaml: icon is recommended\n\n1 chart(s) linted, 0 chart(s) failed\n".into(),
                    stderr: String::new(),
                })
            }
            HelmRequest::Template {
                release,
                namespace,
                set_values,
                ..
            } => {
                st.events
                    .push(format!("helm:template:{namespace}:{release}"));
                let image_ref = resolve_image_ref(&set_values, st.fail_template_latest_tag);
                Ok(HelmResponse {
                    exit_code: 0,
                    stdout: recorded_helm_template_yaml(&release, &namespace, &image_ref),
                    stderr: String::new(),
                })
            }
            HelmRequest::UpgradeInstall {
                release,
                namespace,
                set_values,
                dry_run,
                create_namespace,
                ..
            } => {
                st.events.push(format!(
                    "helm:upgrade-install:{namespace}:{release}:dry={dry_run}"
                ));
                if !dry_run && create_namespace {
                    st.namespaces.insert(namespace.clone());
                }
                if !st.namespaces.contains(&namespace) {
                    return Ok(HelmResponse {
                        exit_code: 1,
                        stdout: String::new(),
                        stderr: format!(
                            "Error: create: failed to create: namespaces \"{namespace}\" not found"
                        ),
                    });
                }
                let image_ref = resolve_image_ref(&set_values, st.fail_template_latest_tag);
                if !dry_run {
                    let ready = !st.fail_deployment_wait;
                    st.releases.insert(
                        (namespace.clone(), release.clone()),
                        RecordedRelease {
                            release: release.clone(),
                            namespace: namespace.clone(),
                            ready,
                            image_ref,
                        },
                    );
                }
                Ok(HelmResponse {
                    exit_code: 0,
                    stdout: format!(
                        "Release \"{release}\" has been upgraded. Happy Helming!\nSTATUS: deployed\n"
                    ),
                    stderr: String::new(),
                })
            }
            HelmRequest::Status { release, namespace } => {
                st.events.push(format!("helm:status:{namespace}:{release}"));
                if st
                    .releases
                    .contains_key(&(namespace.clone(), release.clone()))
                {
                    Ok(HelmResponse {
                        exit_code: 0,
                        stdout: recorded_helm_status_json(&release, &namespace, "deployed"),
                        stderr: String::new(),
                    })
                } else {
                    Ok(HelmResponse {
                        exit_code: 1,
                        stdout: String::new(),
                        stderr: "Error: release: not found".into(),
                    })
                }
            }
            HelmRequest::List { namespace } => {
                st.events.push(format!("helm:list:{namespace}"));
                let list: Vec<_> = st
                    .releases
                    .values()
                    .filter(|r| r.namespace == namespace)
                    .map(|r| {
                        json!({
                            "name": r.release,
                            "namespace": r.namespace,
                            "revision": "1",
                            "status": "deployed",
                            "chart": "forge-hello-0.1.0",
                            "app_version": "0.1.0"
                        })
                    })
                    .collect();
                Ok(HelmResponse {
                    exit_code: 0,
                    stdout: serde_json::Value::Array(list).to_string(),
                    stderr: String::new(),
                })
            }
            HelmRequest::Uninstall {
                release,
                namespace,
                ignore_not_found,
                ..
            } => {
                st.events
                    .push(format!("helm:uninstall:{namespace}:{release}"));
                let removed = st.releases.remove(&(namespace, release.clone())).is_some();
                if removed || ignore_not_found {
                    Ok(HelmResponse {
                        exit_code: 0,
                        stdout: format!("release \"{release}\" uninstalled\n"),
                        stderr: String::new(),
                    })
                } else {
                    Ok(HelmResponse {
                        exit_code: 1,
                        stdout: String::new(),
                        stderr: format!(
                            "Error: uninstall: Release not loaded: {release}: release: not found"
                        ),
                    })
                }
            }
        }
    }
}

impl IoClient for RecordedHttpProbeClient {
    type Request = HttpProbeRequest;
    type Response = HttpProbeResponse;
    type Error = K8sError;

    fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut st = self.state.lock().expect("cluster lock");
        st.events.push(format!("http:get:{}", req.path));
        let has_ready_release = st.releases.values().any(|r| r.ready);
        if !has_ready_release {
            return Ok(HttpProbeResponse {
                status_code: 503,
                body: r#"{"status":"unavailable","reason":"no ready release"}"#.into(),
            });
        }
        match req.path.as_str() {
            "/healthz" => {
                if st.fail_healthz {
                    Ok(HttpProbeResponse {
                        status_code: 503,
                        body: r#"{"status":"unhealthy","service":"forge-hello-service"}"#.into(),
                    })
                } else {
                    Ok(HttpProbeResponse {
                        status_code: 200,
                        body: RECORDED_HEALTHZ_BODY.into(),
                    })
                }
            }
            "/readyz" => {
                if st.fail_readyz {
                    Ok(HttpProbeResponse {
                        status_code: 503,
                        body: r#"{"status":"not_ready","service":"forge-hello-service"}"#.into(),
                    })
                } else {
                    Ok(HttpProbeResponse {
                        status_code: 200,
                        body: RECORDED_READYZ_BODY.into(),
                    })
                }
            }
            "/hello" => {
                if st.fail_hello {
                    Ok(HttpProbeResponse {
                        status_code: 200,
                        body: r#"{"service":"forge-hello-service","version":"0.1.0","status":"error"}"#.into(),
                    })
                } else {
                    Ok(HttpProbeResponse {
                        status_code: 200,
                        body: RECORDED_HELLO_BODY.into(),
                    })
                }
            }
            _ => Ok(HttpProbeResponse {
                status_code: 404,
                body: r#"{"status":"not_found"}"#.into(),
            }),
        }
    }
}
