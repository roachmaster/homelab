//! Production `ureq = "=3.5.2"` (`rustls`) HTTPS `IoClient` adapter for `forge-pod-gc`.

use super::reaper::{
    parse_namespace_pods_value, validate_pod_name, PodGcConfig, PodGcKubeRequest, PodGcKubeResponse,
};
use crate::error::K8sError;
use crate::validation::validate_dns_label;
use forge_clients::fs::FsOps;
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

const MAX_CA_PEM_BYTES: usize = 128 * 1024;
const MAX_BEARER_TOKEN_BYTES: usize = 16 * 1024;
const MAX_API_BODY_BYTES: u64 = 4 * 1024 * 1024;

/// Production HTTPS Kubernetes REST `IoClient` authenticated with a projected ServiceAccount token.
#[derive(Clone)]
pub struct TlsPodGcKubeClient {
    config: PodGcConfig,
    host_fs: Arc<dyn FsOps>,
    agent: ureq::Agent,
}

impl fmt::Debug for TlsPodGcKubeClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsPodGcKubeClient")
            .field("api_server_url", &self.config.api_server_url)
            .field("namespaces", &self.config.namespaces)
            .field("bearer_token", &"[redacted]")
            .finish()
    }
}

impl TlsPodGcKubeClient {
    /// Construct a TLS-pinned `ureq::Agent` from cluster CA PEM. Performs zero network I/O.
    pub fn from_config(config: PodGcConfig, host_fs: Arc<dyn FsOps>) -> Result<Self, K8sError> {
        config.validate()?;
        let ca_pem = host_fs.read_bytes(config.ca_cert_path.clone())?;
        if ca_pem.is_empty() || ca_pem.len() > MAX_CA_PEM_BYTES {
            return Err(K8sError::Config(format!(
                "cluster CA bundle `{}` must be 1..={MAX_CA_PEM_BYTES} bytes",
                config.ca_cert_path.display()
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

    pub fn config(&self) -> &PodGcConfig {
        &self.config
    }

    fn enforce_namespace_scope(&self, namespace: &str) -> Result<(), K8sError> {
        validate_dns_label("namespace", namespace)?;
        if !self.config.namespaces.iter().any(|ns| ns == namespace) {
            return Err(K8sError::Admission(format!(
                "forge-pod-gc refused out-of-scope namespace `{namespace}`"
            )));
        }
        Ok(())
    }

    fn read_bearer_header(&self) -> Result<String, K8sError> {
        let raw = self
            .host_fs
            .read_bytes(self.config.bearer_token_path.clone())?;
        if raw.is_empty() || raw.len() > MAX_BEARER_TOKEN_BYTES {
            return Err(K8sError::Config(
                "invalid projected Kubernetes bearer token length".into(),
            ));
        }
        let token = String::from_utf8(raw)
            .map_err(|_| K8sError::Config("projected bearer token is not valid UTF-8".into()))?;
        let trimmed = token.trim();
        if trimmed.is_empty()
            || trimmed
                .bytes()
                .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')))
        {
            return Err(K8sError::Config(
                "projected bearer token contains invalid characters".into(),
            ));
        }
        Ok(format!("Bearer {trimmed}"))
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.config.normalized_api_server_url())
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

    fn delete_json(&self, auth: &str, path: &str) -> Result<(u16, Value), K8sError> {
        let mut resp = self
            .agent
            .delete(self.endpoint(path))
            .header("Authorization", auth)
            .call()
            .map_err(|_| K8sError::HttpProbe(format!("K3s API DELETE `{path}` failed")))?;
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

impl IoClient for TlsPodGcKubeClient {
    type Request = PodGcKubeRequest;
    type Response = PodGcKubeResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            PodGcKubeRequest::ListNamespacePods { namespace } => {
                self.enforce_namespace_scope(&namespace)?;
                let auth = self.read_bearer_header()?;
                let list_path = format!("/api/v1/namespaces/{namespace}/pods");
                let (code, body) = self.get_json(&auth, &list_path)?;
                ensure_2xx(code, "LIST Pods")?;
                let pods = parse_namespace_pods_value(&body, &namespace)?;
                Ok(PodGcKubeResponse::NamespacePods(pods))
            }
            PodGcKubeRequest::DeletePod {
                namespace,
                name,
                uid,
            } => {
                self.enforce_namespace_scope(&namespace)?;
                validate_pod_name(&name)?;
                let auth = self.read_bearer_header()?;
                let pod_path = format!("/api/v1/namespaces/{namespace}/pods/{name}");
                let (get_code, current) = self.get_json(&auth, &pod_path)?;
                if get_code == 404 {
                    return Ok(PodGcKubeResponse::PodDeleted {
                        already_absent: true,
                    });
                }
                ensure_2xx(get_code, "GET Pod before delete")?;
                if let Some(observed_uid) = current["metadata"]["uid"].as_str() {
                    if !uid.is_empty() && observed_uid != uid {
                        return Err(K8sError::Validation(format!(
                            "pod `{namespace}/{name}` uid changed before delete"
                        )));
                    }
                }
                let observed_phase = current["status"]["phase"].as_str().unwrap_or("");
                if !matches!(observed_phase, "Failed" | "Succeeded") {
                    return Err(K8sError::Admission(format!(
                        "refusing delete for non-terminal pod `{namespace}/{name}`"
                    )));
                }
                let delete_path = format!("{pod_path}?gracePeriodSeconds=0");
                let (del_code, _) = self.delete_json(&auth, &delete_path)?;
                if del_code == 404 {
                    return Ok(PodGcKubeResponse::PodDeleted {
                        already_absent: true,
                    });
                }
                ensure_2xx(del_code, "DELETE Pod")?;
                Ok(PodGcKubeResponse::PodDeleted {
                    already_absent: false,
                })
            }
        }
    }
}
