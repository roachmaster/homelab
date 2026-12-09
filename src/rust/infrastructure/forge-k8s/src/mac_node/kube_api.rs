//! Production `ureq = "=3.5.2"` (`rustls`) HTTPS `IoClient` adapter for the K3s API server.

use super::config::{
    MacNodeConfig, ANNOTATION_EGRESS_REPOS, ENV_EGRESS_REPOS, TAINT_DEDICATED_EFFECT,
    TAINT_DEDICATED_KEY, TAINT_DEDICATED_VALUE,
};
use super::port::{
    MacAssignedPod, MacEventSpec, MacKubeRequest, MacKubeResponse, MacNodeLeaseSpec, MacNodeSpec,
    MacPodOutcome, MacPodPhase, MacPodStatusPatch,
};
use crate::error::K8sError;
use forge_clients::fs::FsOps;
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

const MAX_CA_PEM_BYTES: usize = 128 * 1024;
const MAX_BEARER_TOKEN_BYTES: usize = 16 * 1024;
const MAX_API_BODY_BYTES: u64 = 4 * 1024 * 1024;

/// Production HTTPS Kubernetes REST `IoClient` authenticated with a node-scoped credential (`B9`).
#[derive(Clone)]
pub struct TlsMacKubeClient {
    config: MacNodeConfig,
    host_fs: Arc<dyn FsOps>,
    agent: ureq::Agent,
}

impl fmt::Debug for TlsMacKubeClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsMacKubeClient")
            .field("api_server_url", &self.config.api_server_url)
            .field("node_name", &self.config.node_name)
            .field("egress_namespace", &self.config.egress_namespace)
            .field("bearer_token", &"[redacted]")
            .finish()
    }
}

impl TlsMacKubeClient {
    /// Construct a TLS-pinned `ureq::Agent` after `Registry::freeze()`. Performs zero network I/O.
    pub fn from_config(config: MacNodeConfig, host_fs: Arc<dyn FsOps>) -> Result<Self, K8sError> {
        config.validate()?;
        let ca_cert_path = config.resolved_ca_cert_path();
        let ca_pem = host_fs.read_bytes(ca_cert_path.clone())?;
        if ca_pem.is_empty() || ca_pem.len() > MAX_CA_PEM_BYTES {
            return Err(K8sError::Config(format!(
                "cluster CA bundle `{}` must be 1..={MAX_CA_PEM_BYTES} bytes",
                ca_cert_path.display()
            )));
        }
        let ca = ureq::tls::Certificate::from_pem(&ca_pem)
            .map_err(|_| K8sError::Config("invalid cluster CA PEM certificate".into()))?;
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::Specific(Arc::new(vec![ca])))
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .tls_config(tls)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(config.request_timeout_secs)))
            .build()
            .into();
        Ok(Self {
            config,
            host_fs,
            agent,
        })
    }

    pub fn config(&self) -> &MacNodeConfig {
        &self.config
    }

    fn enforce_client_scope(&self, request: &MacKubeRequest) -> Result<(), K8sError> {
        match request {
            MacKubeRequest::EnsureNode(spec) if spec.node_name != self.config.node_name => {
                Err(K8sError::Admission(format!(
                    "mac node `{}` refused out-of-scope node registration `{}`",
                    self.config.node_name, spec.node_name
                )))
            }
            MacKubeRequest::RenewLease(spec)
                if spec.lease_namespace != self.config.lease_namespace
                    || spec.lease_name != self.config.node_name
                    || spec.holder_identity != self.config.node_name =>
            {
                Err(K8sError::Admission(format!(
                    "mac node `{}` refused out-of-scope lease renewal `{}/{}`",
                    self.config.node_name, spec.lease_namespace, spec.lease_name
                )))
            }
            MacKubeRequest::ListAssignedPods {
                namespace,
                node_name,
            } if namespace != &self.config.egress_namespace
                || node_name != &self.config.node_name =>
            {
                Err(K8sError::Admission(format!(
                    "mac node `{}` refused out-of-scope pod watch `{namespace}` (`{node_name}`)",
                    self.config.node_name
                )))
            }
            MacKubeRequest::PatchPodStatus(patch)
                if patch.namespace != self.config.egress_namespace =>
            {
                Err(K8sError::Admission(format!(
                    "mac node `{}` refused pod status patch in namespace `{}`",
                    self.config.node_name, patch.namespace
                )))
            }
            MacKubeRequest::EmitEvent(ev)
                if ev.namespace != self.config.egress_namespace
                    || ev.node_name != self.config.node_name =>
            {
                Err(K8sError::Admission(format!(
                    "mac node `{}` refused event emission in namespace `{}`",
                    self.config.node_name, ev.namespace
                )))
            }
            _ => Ok(()),
        }
    }

    fn read_bearer_header(&self) -> Result<String, K8sError> {
        let raw = self
            .host_fs
            .read_bytes(self.config.resolved_bearer_token_path())?;
        if raw.is_empty() || raw.len() > MAX_BEARER_TOKEN_BYTES {
            return Err(K8sError::Config(
                "invalid Mac node Kubernetes bearer token length".into(),
            ));
        }
        let token = String::from_utf8(raw)
            .map_err(|_| K8sError::Config("Mac node bearer token is not valid UTF-8".into()))?;
        let trimmed = token.trim();
        if trimmed.is_empty()
            || trimmed
                .bytes()
                .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
        {
            return Err(K8sError::Config(
                "Mac node bearer token contains invalid characters".into(),
            ));
        }
        Ok(format!("Bearer {trimmed}"))
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{}", self.config.api_server_url, path)
    }

    fn get_json(&self, auth: &str, path: &str) -> Result<(u16, Value), K8sError> {
        let mut resp = self
            .agent
            .get(self.endpoint(path))
            .header("Authorization", auth)
            .call()
            .map_err(|_| K8sError::HttpProbe(format!("K3s API GET `{path}` failed")))?;
        decode_reply(&mut resp, path)
    }

    fn post_json(&self, auth: &str, path: &str, body: &Value) -> Result<(u16, Value), K8sError> {
        let payload = serde_json::to_vec(body)
            .map_err(|e| K8sError::Parse(format!("encode POST `{path}`: {e}")))?;
        let mut resp = self
            .agent
            .post(self.endpoint(path))
            .header("Authorization", auth)
            .header("Content-Type", "application/json")
            .send(payload)
            .map_err(|_| K8sError::HttpProbe(format!("K3s API POST `{path}` failed")))?;
        decode_reply(&mut resp, path)
    }

    fn put_json(&self, auth: &str, path: &str, body: &Value) -> Result<(u16, Value), K8sError> {
        let payload = serde_json::to_vec(body)
            .map_err(|e| K8sError::Parse(format!("encode PUT `{path}`: {e}")))?;
        let mut resp = self
            .agent
            .put(self.endpoint(path))
            .header("Authorization", auth)
            .header("Content-Type", "application/json")
            .send(payload)
            .map_err(|_| K8sError::HttpProbe(format!("K3s API PUT `{path}` failed")))?;
        decode_reply(&mut resp, path)
    }
}

fn decode_reply(
    resp: &mut ureq::http::Response<ureq::Body>,
    path: &str,
) -> Result<(u16, Value), K8sError> {
    let status = resp.status().as_u16();
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_API_BODY_BYTES)
        .read_to_vec()
        .map_err(|_| K8sError::Parse(format!("K3s API response exceeded limit on `{path}`")))?;
    if bytes.is_empty() {
        return Ok((status, Value::Null));
    }
    let val = serde_json::from_slice(&bytes)
        .map_err(|_| K8sError::Parse(format!("invalid JSON from K3s API on `{path}`")))?;
    Ok((status, val))
}

fn ensure_2xx(status: u16, op: &str) -> Result<(), K8sError> {
    match status {
        200..=299 => Ok(()),
        401 | 403 => Err(K8sError::Admission(format!(
            "K3s API denied `{op}` with HTTP {status}"
        ))),
        404 => Err(K8sError::NotReady(format!(
            "K3s resource missing during `{op}` (HTTP 404)"
        ))),
        _ => Err(K8sError::HttpProbe(format!(
            "K3s API `{op}` failed with HTTP {status}"
        ))),
    }
}

fn extract_rv(body: &Value) -> String {
    body["metadata"]["resourceVersion"]
        .as_str()
        .unwrap_or("0")
        .to_string()
}

impl IoClient for TlsMacKubeClient {
    type Request = MacKubeRequest;
    type Response = MacKubeResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.enforce_client_scope(&request)?;
        let auth = self.read_bearer_header()?;

        match request {
            MacKubeRequest::EnsureNode(spec) => {
                let node_path = format!("/api/v1/nodes/{}", spec.node_name);
                let (get_code, current) = self.get_json(&auth, &node_path)?;
                let claimed = match get_code {
                    200 => {
                        let updated = build_node_object_json(&spec, Some(&current));
                        let (put_code, body) = self.put_json(&auth, &node_path, &updated)?;
                        ensure_2xx(put_code, "PUT Node")?;
                        body
                    }
                    404 => {
                        let created = build_node_object_json(&spec, None);
                        let (post_code, body) = self.post_json(&auth, "/api/v1/nodes", &created)?;
                        ensure_2xx(post_code, "POST Node")?;
                        body
                    }
                    other => {
                        ensure_2xx(other, "GET Node")?;
                        current
                    }
                };
                let status_path = format!("{node_path}/status");
                let status_payload = build_node_status_put_json(&spec, &claimed);
                let (st_code, st_body) = self.put_json(&auth, &status_path, &status_payload)?;
                ensure_2xx(st_code, "PUT Node/status")?;
                Ok(MacKubeResponse::NodeEnsured {
                    resource_version: extract_rv(&st_body),
                })
            }
            MacKubeRequest::RenewLease(spec) => {
                let lease_path = format!(
                    "/apis/coordination.k8s.io/v1/namespaces/{}/leases/{}",
                    spec.lease_namespace, spec.lease_name
                );
                let (get_code, current) = self.get_json(&auth, &lease_path)?;
                let body = match get_code {
                    200 => {
                        let payload = build_lease_json(&spec, Some(&current));
                        let (put_code, out) = self.put_json(&auth, &lease_path, &payload)?;
                        ensure_2xx(put_code, "PUT Lease")?;
                        out
                    }
                    404 => {
                        let create_path = format!(
                            "/apis/coordination.k8s.io/v1/namespaces/{}/leases",
                            spec.lease_namespace
                        );
                        let payload = build_lease_json(&spec, None);
                        let (post_code, out) = self.post_json(&auth, &create_path, &payload)?;
                        ensure_2xx(post_code, "POST Lease")?;
                        out
                    }
                    other => {
                        ensure_2xx(other, "GET Lease")?;
                        current
                    }
                };
                Ok(MacKubeResponse::LeaseRenewed {
                    resource_version: extract_rv(&body),
                })
            }
            MacKubeRequest::ListAssignedPods {
                namespace,
                node_name,
            } => {
                let list_path = format!(
                    "/api/v1/namespaces/{namespace}/pods?fieldSelector=spec.nodeName%3D{node_name}"
                );
                let (code, body) = self.get_json(&auth, &list_path)?;
                ensure_2xx(code, "LIST Pods")?;
                let pods = parse_assigned_pods_value(&body, &node_name)?;
                Ok(MacKubeResponse::AssignedPods(pods))
            }
            MacKubeRequest::PatchPodStatus(patch) => {
                let pod_path = format!("/api/v1/namespaces/{}/pods/{}", patch.namespace, patch.name);
                let (get_code, current) = self.get_json(&auth, &pod_path)?;
                ensure_2xx(get_code, "GET Pod before status update")?;
                let observed_node = current["spec"]["nodeName"].as_str().unwrap_or("");
                if observed_node != self.config.node_name {
                    return Err(K8sError::Admission(format!(
                        "refusing status update for pod `{}` assigned to `{observed_node}`",
                        patch.name
                    )));
                }
                if let Some(observed_uid) = current["metadata"]["uid"].as_str() {
                    if !patch.uid.is_empty() && observed_uid != patch.uid {
                        return Err(K8sError::Validation(format!(
                            "pod `{}` uid changed before status update",
                            patch.name
                        )));
                    }
                }
                let status_path = format!("{pod_path}/status");
                let payload = build_pod_status_put_json(&patch, &current);
                let (put_code, out) = self.put_json(&auth, &status_path, &payload)?;
                ensure_2xx(put_code, "PUT Pod/status")?;
                Ok(MacKubeResponse::PodStatusPatched {
                    resource_version: extract_rv(&out),
                })
            }
            MacKubeRequest::EmitEvent(ev) => {
                let events_path = format!("/api/v1/namespaces/{}/events", ev.namespace);
                let payload = build_event_json(&ev);
                let (code, out) = self.post_json(&auth, &events_path, &payload)?;
                ensure_2xx(code, "POST Event")?;
                let event_name = out["metadata"]["name"]
                    .as_str()
                    .unwrap_or("mac-node-event")
                    .to_string();
                Ok(MacKubeResponse::EventEmitted { event_name })
            }
        }
    }
}

/// Construct or merge a Kubernetes `v1/Node` JSON document preserving `resourceVersion`,
/// existing annotations, and immutable `spec.podCIDR` / `spec.podCIDRs` when updating.
pub fn build_node_object_json(spec: &MacNodeSpec, existing: Option<&Value>) -> Value {
    let mut labels = existing
        .and_then(|v| v["metadata"]["labels"].as_object())
        .cloned()
        .unwrap_or_default();
    labels.insert(
        "kubernetes.io/hostname".into(),
        Value::String(spec.node_name.clone()),
    );
    labels.insert(
        "kubernetes.io/os".into(),
        Value::String(spec.os.clone()),
    );
    labels.insert(
        "kubernetes.io/arch".into(),
        Value::String(spec.arch.clone()),
    );
    for (k, v) in &spec.labels {
        labels.insert(k.clone(), Value::String(v.clone()));
    }

    let mut metadata = serde_json::Map::new();
    metadata.insert("name".into(), Value::String(spec.node_name.clone()));
    metadata.insert("labels".into(), Value::Object(labels));
    if let Some(annotations) = existing.and_then(|v| v["metadata"]["annotations"].as_object()) {
        metadata.insert("annotations".into(), Value::Object(annotations.clone()));
    }
    if let Some(rv) = existing.and_then(|v| v["metadata"]["resourceVersion"].as_str()) {
        metadata.insert("resourceVersion".into(), Value::String(rv.to_string()));
    }

    let mut node_spec = serde_json::Map::new();
    if let Some(existing_spec) = existing.and_then(|v| v["spec"].as_object()) {
        if let Some(pod_cidr) = existing_spec.get("podCIDR").filter(|v| !v.is_null()) {
            node_spec.insert("podCIDR".into(), pod_cidr.clone());
        }
        if let Some(pod_cidrs) = existing_spec.get("podCIDRs").filter(|v| !v.is_null()) {
            node_spec.insert("podCIDRs".into(), pod_cidrs.clone());
        }
    }
    node_spec.insert(
        "taints".into(),
        json!([
            {
                "key": spec.taint.key,
                "value": spec.taint.value,
                "effect": spec.taint.effect,
            }
        ]),
    );

    json!({
        "apiVersion": "v1",
        "kind": "Node",
        "metadata": Value::Object(metadata),
        "spec": Value::Object(node_spec),
    })
}

/// Construct a `PUT /api/v1/nodes/{name}/status` document advertising `Ready=True` and capacity.
pub(crate) fn build_node_status_put_json(spec: &MacNodeSpec, current_node: &Value) -> Value {
    let mut doc = current_node.clone();
    doc["status"] = json!({
        "capacity": {
            "cpu": spec.capacity.cpu,
            "memory": spec.capacity.memory,
            "pods": spec.capacity.pods,
        },
        "allocatable": {
            "cpu": spec.capacity.cpu,
            "memory": spec.capacity.memory,
            "pods": spec.capacity.pods,
        },
        "nodeInfo": {
            "operatingSystem": spec.os,
            "architecture": spec.arch,
            "kubeletVersion": spec.kubelet_version,
        },
        "conditions": [
            {
                "type": "Ready",
                "status": "True",
                "lastHeartbeatTime": spec.timestamp_rfc3339,
                "lastTransitionTime": spec.timestamp_rfc3339,
                "reason": "ForgeMacNodeReady",
                "message": "thin native macOS egress process holds active TLS session and rooted outbox",
            }
        ]
    });
    doc
}

pub(crate) fn build_lease_json(spec: &MacNodeLeaseSpec, existing: Option<&Value>) -> Value {
    let mut metadata = serde_json::Map::new();
    metadata.insert("name".into(), Value::String(spec.lease_name.clone()));
    metadata.insert(
        "namespace".into(),
        Value::String(spec.lease_namespace.clone()),
    );
    if let Some(rv) = existing.and_then(|v| v["metadata"]["resourceVersion"].as_str()) {
        metadata.insert("resourceVersion".into(), Value::String(rv.to_string()));
    }
    json!({
        "apiVersion": "coordination.k8s.io/v1",
        "kind": "Lease",
        "metadata": Value::Object(metadata),
        "spec": {
            "holderIdentity": spec.holder_identity,
            "leaseDurationSeconds": spec.lease_duration_secs,
            "renewTime": spec.renew_time_micro_rfc3339,
        }
    })
}

pub(crate) fn build_pod_status_put_json(patch: &MacPodStatusPatch, current_pod: &Value) -> Value {
    let mut doc = current_pod.clone();
    let (phase, reason, message, start_time, container_state, ready) = match &patch.outcome {
        MacPodOutcome::Running { started_at_rfc3339 } => (
            "Running",
            "Started",
            "Executing Mac Google Drive egress tasks",
            Some(started_at_rfc3339.clone()),
            json!({ "running": { "startedAt": started_at_rfc3339 } }),
            true,
        ),
        MacPodOutcome::Succeeded {
            started_at_rfc3339,
            finished_at_rfc3339,
            message,
        } => (
            "Succeeded",
            "Completed",
            message.as_str(),
            Some(started_at_rfc3339.clone()),
            json!({
                "terminated": {
                    "exitCode": 0,
                    "reason": "Completed",
                    "message": message,
                    "startedAt": started_at_rfc3339,
                    "finishedAt": finished_at_rfc3339,
                }
            }),
            false,
        ),
        MacPodOutcome::Failed {
            started_at_rfc3339,
            finished_at_rfc3339,
            reason,
            message,
        } => (
            "Failed",
            reason.as_str(),
            message.as_str(),
            started_at_rfc3339
                .clone()
                .or_else(|| Some(finished_at_rfc3339.clone())),
            json!({
                "terminated": {
                    "exitCode": 1,
                    "reason": reason,
                    "message": message,
                    "startedAt": started_at_rfc3339.as_deref().unwrap_or(finished_at_rfc3339.as_str()),
                    "finishedAt": finished_at_rfc3339,
                }
            }),
            false,
        ),
    };

    let mut status = json!({
        "phase": phase,
        "reason": reason,
        "message": message,
        "containerStatuses": [
            {
                "name": patch.container_name,
                "image": "forge.local/mac-egress-role:stage1",
                "imageID": "forge.local/mac-egress-role@sha256:0000000000000000000000000000000000000000000000000000000000000000",
                "ready": ready,
                "restartCount": 0,
                "state": container_state,
            }
        ]
    });
    if let Some(st) = start_time {
        status["startTime"] = Value::String(st);
    }
    doc["status"] = status;
    doc
}

pub(crate) fn build_event_json(ev: &MacEventSpec) -> Value {
    let suffix: String = ev
        .timestamp_rfc3339
        .bytes()
        .filter(|b| b.is_ascii_digit())
        .map(char::from)
        .collect();
    let event_name = format!(
        "{}.{}.{}",
        ev.pod_name,
        ev.reason.to_ascii_lowercase(),
        suffix
    );
    json!({
        "apiVersion": "v1",
        "kind": "Event",
        "metadata": {
            "name": event_name,
            "namespace": ev.namespace,
        },
        "involvedObject": {
            "apiVersion": "v1",
            "kind": "Pod",
            "name": ev.pod_name,
            "namespace": ev.namespace,
            "uid": ev.pod_uid,
        },
        "reason": ev.reason,
        "message": ev.message,
        "type": ev.event_type.as_k8s_str(),
        "source": {
            "component": "forge-mac-node",
            "host": ev.node_name,
        },
        "reportingComponent": "forge-mac-node",
        "reportingInstance": ev.node_name,
        "firstTimestamp": ev.timestamp_rfc3339,
        "lastTimestamp": ev.timestamp_rfc3339,
        "count": 1,
    })
}

/// Parse a `PodList` JSON payload and filter strictly to `spec.nodeName == expected_node` (`B3`).
pub fn parse_assigned_pods_json(
    raw: &str,
    expected_node: &str,
) -> Result<Vec<MacAssignedPod>, K8sError> {
    let body: Value =
        serde_json::from_str(raw).map_err(|e| K8sError::Parse(format!("parse PodList: {e}")))?;
    parse_assigned_pods_value(&body, expected_node)
}

fn parse_assigned_pods_value(
    body: &Value,
    expected_node: &str,
) -> Result<Vec<MacAssignedPod>, K8sError> {
    let items = body["items"]
        .as_array()
        .ok_or_else(|| K8sError::Parse("PodList JSON missing `items` array".into()))?;
    let mut out = Vec::new();
    for item in items {
        let node_name = item["spec"]["nodeName"].as_str().unwrap_or("");
        if node_name != expected_node {
            continue;
        }
        let name = item["metadata"]["name"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let namespace = item["metadata"]["namespace"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if name.is_empty() || namespace.is_empty() {
            continue;
        }
        let uid = item["metadata"]["uid"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let resource_version = item["metadata"]["resourceVersion"]
            .as_str()
            .unwrap_or("0")
            .to_string();
        let deletion_timestamp = item["metadata"]["deletionTimestamp"]
            .as_str()
            .map(str::to_string);
        let phase = MacPodPhase::from_k8s_str(item["status"]["phase"].as_str().unwrap_or(""));
        let container_name = item["spec"]["containers"]
            .as_array()
            .and_then(|c| c.first())
            .and_then(|c| c["name"].as_str())
            .unwrap_or("egress")
            .to_string();
        let tolerates_mac_egress = item["spec"]["tolerations"]
            .as_array()
            .is_some_and(|tols| {
                tols.iter().any(|t| {
                    let key_ok = t["key"].as_str() == Some(TAINT_DEDICATED_KEY);
                    let effect_ok = t["effect"].as_str().is_none_or(|e| e == TAINT_DEDICATED_EFFECT);
                    let op = t["operator"].as_str().unwrap_or("Equal");
                    let val_ok = op == "Exists"
                        || t["value"].as_str() == Some(TAINT_DEDICATED_VALUE);
                    key_ok && effect_ok && val_ok
                })
            });

        let raw_repos = item["metadata"]["annotations"][ANNOTATION_EGRESS_REPOS]
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                item["spec"]["containers"]
                    .as_array()
                    .and_then(|containers| {
                        containers.iter().find_map(|c| {
                            c["env"].as_array().and_then(|envs| {
                                envs.iter().find_map(|e| {
                                    (e["name"].as_str() == Some(ENV_EGRESS_REPOS))
                                        .then(|| e["value"].as_str().unwrap_or("").to_string())
                                })
                            })
                        })
                    })
            })
            .unwrap_or_default();
        let requested_repos = raw_repos
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();

        out.push(MacAssignedPod {
            name,
            namespace,
            uid,
            resource_version,
            node_name: node_name.to_string(),
            container_name,
            phase,
            deletion_timestamp,
            tolerates_mac_egress,
            requested_repos,
        });
    }
    Ok(out)
}
