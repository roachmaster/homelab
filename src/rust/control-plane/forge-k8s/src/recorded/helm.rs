//! Recorded in-memory `HelmRequest` client backed by the shared cluster state.

use super::fixtures::{
    recorded_helm_status_json, recorded_helm_template_yaml, RECORDED_HELM_VERSION_OUTPUT,
};
use super::state::{resolve_image_ref, ClusterState, RecordedRelease};
use crate::error::K8sError;
use crate::port::{HelmRequest, HelmResponse};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::sync::{Arc, Mutex};

/// Recorded in-memory `HelmRequest` `IoClient` backed by `RecordedLiveSmokeCluster`.
#[derive(Clone, Debug)]
pub struct RecordedHelmClient {
    pub(super) state: Arc<Mutex<ClusterState>>,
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
