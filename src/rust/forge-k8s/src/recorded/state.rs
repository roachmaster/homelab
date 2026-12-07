//! Shared in-memory cluster model for the recorded k3s, Helm, and HTTP doubles.

use super::fixtures::RECORDED_IMAGE_DIGEST;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(super) struct RecordedRelease {
    pub(super) release: String,
    pub(super) namespace: String,
    pub(super) ready: bool,
    pub(super) image_ref: String,
}

#[derive(Clone, Debug)]
pub(super) struct ClusterState {
    pub(super) node_ready: bool,
    pub(super) namespaces: BTreeSet<String>,
    pub(super) releases: BTreeMap<(String, String), RecordedRelease>,
    pub(super) fail_helm_lint: bool,
    pub(super) fail_template_latest_tag: bool,
    pub(super) fail_deployment_wait: bool,
    pub(super) fail_healthz: bool,
    pub(super) fail_readyz: bool,
    pub(super) fail_hello: bool,
    pub(super) fail_cleanup_delete_namespace: bool,
    pub(super) events: Vec<String>,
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

pub(super) fn resolve_image_ref(
    set_values: &BTreeMap<String, String>,
    force_latest: bool,
) -> String {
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

pub(super) fn matching_releases<'a>(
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

pub(super) fn active_image_ref<'a>(
    state: &'a ClusterState,
    matched: &[(&str, &str, bool)],
) -> &'a str {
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
