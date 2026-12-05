//! Authenticated, bounded requests to the installed Kubernetes API. The token rotates on disk.
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::{fs::File, io::Read, path::Path, time::Duration};

pub(super) enum ApiRequest {
    Get(String),
    Create(String, Value),
    Replace(String, Value),
}
pub(super) struct ApiReply {
    pub(super) status: u16,
    pub(super) body: Value,
}
#[derive(Clone)]
pub(super) struct ClusterApi(ureq::Agent);
const ROOT: &str = "/run/forge-kube";
fn projected(name: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(Path::new(ROOT).join(name))
        .map_err(|_| "missing Kubernetes credential projection")?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read Kubernetes credential")?;
    if bytes.is_empty() || bytes.len() > limit {
        return Err("invalid Kubernetes credential size".into());
    }
    Ok(bytes)
}
impl ClusterApi {
    pub(super) fn installed() -> Result<Self, String> {
        let ca = ureq::tls::Certificate::from_pem(&projected("ca.crt", 128 * 1024)?)
            .map_err(|_| "invalid cluster CA")?;
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::Specific(std::sync::Arc::new(vec![
                ca,
            ])))
            .build();
        Ok(Self(
            ureq::Agent::config_builder()
                .proxy(None)
                .tls_config(tls)
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(10)))
                .build()
                .into(),
        ))
    }
}
impl IoClient for ClusterApi {
    type Request = ApiRequest;
    type Response = ApiReply;
    type Error = String;
    fn execute(&self, req: ApiRequest) -> Result<ApiReply, String> {
        let token = String::from_utf8(projected("token", 16 * 1024)?)
            .map_err(|_| "invalid token encoding")?;
        let token = token.trim();
        if token.is_empty()
            || token
                .bytes()
                .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')))
        {
            return Err("invalid service account token".into());
        }
        let auth = format!("Bearer {token}");
        let endpoint = |path: &str| format!("https://kubernetes.default.svc{path}");
        let mut response = match req {
            ApiRequest::Get(path) => self
                .0
                .get(endpoint(&path))
                .header("Authorization", &auth)
                .call(),
            ApiRequest::Replace(path, body) => self
                .0
                .put(endpoint(&path))
                .header("Authorization", &auth)
                .header("Content-Type", "application/json")
                .send(serde_json::to_vec(&body).map_err(|_| "invalid Kubernetes body")?),
            ApiRequest::Create(path, body) => self
                .0
                .post(endpoint(&path))
                .header("Authorization", &auth)
                .header("Content-Type", "application/json")
                .send(serde_json::to_vec(&body).map_err(|_| "invalid Kubernetes body")?),
        }
        .map_err(|_| "workspace Kubernetes API unavailable")?;
        let status = response.status().as_u16();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(2 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| "invalid Kubernetes response length")?;
        Ok(ApiReply {
            status,
            body: serde_json::from_slice(&bytes).map_err(|_| "invalid Kubernetes response")?,
        })
    }
}
