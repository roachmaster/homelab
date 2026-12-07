//! Recorded in-memory `K3sRequest` client backed by the shared cluster state.

use super::fixtures::{
    recorded_configmaps_json, recorded_deployments_json, recorded_endpoints_json,
    recorded_namespaces_json, recorded_nodes_json, recorded_pods_json, recorded_services_json,
    RECORDED_K3S_VERSION_OUTPUT, RECORDED_KUBECTL_VERSION_JSON,
};
use super::state::{active_image_ref, matching_releases, ClusterState};
use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse};
use forge_core::io_client::IoClient;
use std::sync::{Arc, Mutex};

/// Recorded in-memory `K3sRequest` `IoClient` backed by `RecordedLiveSmokeCluster`.
#[derive(Clone, Debug)]
pub struct RecordedK3sClient {
    pub(super) state: Arc<Mutex<ClusterState>>,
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
