//! Resolve the private K3s broker and apply the declared JetStream topology.

use crate::error::K8sError;
use crate::mcp_release::small_file;
use crate::port::{K3sRequest, K3sResponse, KubectlOutput};
use crate::runtime_release::orchestrator::{list_dead_letters, ListedDeadLetter};
use crate::validation::validate_dns_label;
use forge_clients::fs::FsOps;
use forge_clients::jetstream::{
    ConfigureReport, ConfigureRequest, Credentials, JetStreamError, JetStreamSession, Topology,
};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, net::Ipv4Addr, path::Path, time::Duration};

pub const NAMESPACE: &str = "cicd";
const SERVICE: &str = "forge-jetstream";
const PORT: u16 = 4222;
const MIB: i64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    task_max_bytes: i64,
    #[serde(default)]
    task_max_deliver: Option<i64>,
    #[serde(default)]
    task_max_age_seconds: Option<u64>,
    release_max_bytes: i64,
    release_max_age_seconds: u64,
    task_pools: Vec<String>,
    #[serde(default)]
    retire_empty_task_consumers: Vec<String>,
    release_consumers: Vec<String>,
    #[serde(default)]
    guardian_streams: bool,
    #[serde(default)]
    workspace_consumers: Vec<String>,
}

impl Declaration {
    fn topology(self) -> Result<Topology, K8sError> {
        if self
            .task_max_deliver
            .is_some_and(|n| !(2..=100).contains(&n))
            || self
                .task_max_age_seconds
                .is_some_and(|s| !(3600..=31 * 86400).contains(&s))
            || self.task_max_deliver.is_some() && self.task_max_age_seconds.is_none()
            || !(MIB..=512 * MIB).contains(&self.task_max_bytes)
            || !(MIB..=128 * MIB).contains(&self.release_max_bytes)
            || !(60..=31 * 86400).contains(&self.release_max_age_seconds)
        {
            return Err(K8sError::Validation(
                "JetStream capacity or retention is outside its declared envelope".into(),
            ));
        }
        validate_consumers("task pool", &self.task_pools)?;
        validate_consumers("release consumer", &self.release_consumers)?;
        if !self.workspace_consumers.is_empty() {
            validate_consumers("workspace consumer", &self.workspace_consumers)?;
        }
        if !self.retire_empty_task_consumers.is_empty() {
            validate_consumers("retiring task consumer", &self.retire_empty_task_consumers)?;
            if self
                .retire_empty_task_consumers
                .iter()
                .any(|name| self.task_pools.contains(name))
            {
                return Err(K8sError::Validation(
                    "active task pools cannot be retired".into(),
                ));
            }
        }
        Ok(Topology {
            task_max_bytes: self.task_max_bytes,
            guardian_streams: self.guardian_streams,
            task_max_deliver: self.task_max_deliver,
            task_max_age: Duration::from_secs(self.task_max_age_seconds.unwrap_or_default()),
            release_max_bytes: self.release_max_bytes,
            release_max_age: Duration::from_secs(self.release_max_age_seconds),
            task_pools: self.task_pools,
            retire_empty_task_consumers: self.retire_empty_task_consumers,
            release_consumers: self.release_consumers,
            workspace_consumers: self.workspace_consumers,
        })
    }
}

fn validate_consumers(field: &str, values: &[String]) -> Result<(), K8sError> {
    if values.is_empty() || values.len() > 32 {
        return Err(K8sError::Validation(format!("invalid {field} count")));
    }
    let mut seen = BTreeSet::new();
    for value in values {
        validate_dns_label(field, value)?;
        if !seen.insert(value) {
            return Err(K8sError::Validation(format!("duplicate {field}")));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Admin {
    username: String,
    password: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub task_consumers: usize,
    pub release_consumers: usize,
    pub workspace_consumers: usize,
}

pub struct DlqListRequest {
    pub endpoint: String,
    pub credentials: Credentials,
    pub limit: usize,
}

pub struct SystemOrchestratorDlqReader;

impl IoClient for SystemOrchestratorDlqReader {
    type Request = DlqListRequest;
    type Response = Vec<ListedDeadLetter>;
    type Error = K8sError;

    fn execute(&self, request: DlqListRequest) -> Result<Vec<ListedDeadLetter>, K8sError> {
        let session = JetStreamSession::connect(&request.endpoint, request.credentials, "_INBOX")
            .map_err(|error| K8sError::NotReady(error.to_string()))?;
        list_dead_letters(&session, request.limit)
    }
}

fn resolve_admin_broker(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
) -> Result<(String, Credentials), K8sError> {
    let service = k3s.execute(K3sRequest::KubectlGet {
        resource: format!("service/{SERVICE}"),
        namespace: Some(NAMESPACE.into()),
        all_namespaces: false,
        selector: None,
        output: Some(KubectlOutput::Json),
    })?;
    if service.exit_code != 0 {
        return Err(K8sError::NotReady(
            "private JetStream Service is unavailable".into(),
        ));
    }
    let endpoint = endpoint(&service.stdout)?;

    let secret = k3s.execute(K3sRequest::ReadJetStreamAdmin)?;
    if secret.exit_code != 0 {
        return Err(K8sError::NotReady(
            "JetStream administrator Secret is unavailable".into(),
        ));
    }
    let admin: Admin = serde_json::from_slice(&secret.stdout)
        .map_err(|_| K8sError::Validation("invalid JetStream administrator Secret".into()))?;
    if admin.username != "admin" || admin.password.len() < 32 {
        return Err(K8sError::Validation(
            "incomplete JetStream administrator Secret".into(),
        ));
    }
    Ok((
        endpoint,
        Credentials {
            username: admin.username,
            password: admin.password,
        },
    ))
}

pub fn list_orchestrator_dlq(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    reader: &impl IoClient<Request = DlqListRequest, Response = Vec<ListedDeadLetter>, Error = K8sError>,
    limit: usize,
) -> Result<Vec<ListedDeadLetter>, K8sError> {
    if limit == 0 || limit > 256 {
        return Err(K8sError::Validation(
            "dead-letter listing limit must be between 1 and 256".into(),
        ));
    }
    let (endpoint, credentials) = resolve_admin_broker(k3s)?;
    reader.execute(DlqListRequest {
        endpoint,
        credentials,
        limit,
    })
}

pub fn configure(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    broker: &impl IoClient<
        Request = ConfigureRequest,
        Response = ConfigureReport,
        Error = JetStreamError,
    >,
    path: &Path,
) -> Result<Report, K8sError> {
    let declaration = small_file(fs, path, 16 * 1024)?;
    let declaration: Declaration = serde_yaml_ng::from_slice(&declaration)
        .map_err(|_| K8sError::Validation("invalid JetStream declaration".into()))?;
    let topology = declaration.topology()?;
    let (endpoint, credentials) = resolve_admin_broker(k3s)?;
    let report = broker
        .execute(ConfigureRequest {
            endpoint,
            credentials,
            topology,
        })
        .map_err(|error| K8sError::NotReady(error.to_string()))?;
    Ok(Report {
        task_consumers: report.task_consumers,
        release_consumers: report.release_consumers,
        workspace_consumers: report.workspace_consumers,
    })
}

fn endpoint(service: &[u8]) -> Result<String, K8sError> {
    let invalid = || K8sError::Validation("expected the private Forge JetStream Service".into());
    let service: Value = serde_json::from_slice(service).map_err(|_| invalid())?;
    let matches = |path, value| service.pointer(path).and_then(Value::as_str) == Some(value);
    let ports = service.pointer("/spec/ports").and_then(Value::as_array);
    if !matches("/metadata/name", SERVICE)
        || !matches("/metadata/namespace", NAMESPACE)
        || !matches("/metadata/annotations/meta.helm.sh~1release-name", SERVICE)
        || !matches("/spec/selector/app.kubernetes.io~1name", SERVICE)
        || !matches("/spec/type", "ClusterIP")
        || service
            .pointer("/spec/externalIPs")
            .and_then(Value::as_array)
            .is_some_and(|ips| !ips.is_empty())
        || !ports.is_some_and(|ports| {
            ports.len() == 1 && ports[0]["port"].as_u64() == Some(u64::from(PORT))
        })
    {
        return Err(invalid());
    }
    let ip = service
        .pointer("/spec/clusterIP")
        .and_then(Value::as_str)
        .and_then(|value| value.parse::<Ipv4Addr>().ok())
        .filter(Ipv4Addr::is_private)
        .ok_or_else(invalid)?;
    Ok(format!("nats://{ip}:{PORT}"))
}
