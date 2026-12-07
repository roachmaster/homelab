//! Gated live k3s smoke verification task (Tier 4, behavioral port of
//! `forge-llm-k3s-role-smoke.sh` + `helm-service-health.sh` over `IoClient` ports).

use crate::config::HelmConfig;
use crate::error::K8sError;
use crate::helm::tasks::{HelmUpgradeInstallInput, HelmUpgradeInstallTask};
use crate::k3s::parse::parse_nodes_json;
use crate::port::{
    HelmRequest, HelmResponse, HttpProbeRequest, HttpProbeResponse, K3sRequest, K3sResponse,
    KubectlOutput,
};
use crate::validation::{validate_chart_path, validate_dns_label, validate_no_parent_traversal};
use crate::verify::contract::{HelmContractCheckInput, HelmContractCheckTask};
use crate::verify::health::{
    HelmServiceHealthInput, HelmServiceHealthReport, HelmServiceHealthTask,
};
use forge_clients::fs::FsOps;
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Input for gated `k3s.live_smoke`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveK3sSmokeInput {
    /// Must be explicitly `true`; otherwise fails closed before touching any port.
    pub opt_in_live_cluster: bool,
    pub release: String,
    pub namespace: String,
    pub chart_dir: PathBuf,
    pub values_files: Vec<PathBuf>,
    pub set_values: BTreeMap<String, String>,
    pub set_string_values: BTreeMap<String, String>,
    pub probe_host: String,
    pub probe_port: u16,
    pub probe_timeout_ms: u64,
    pub wait_timeout_secs: u64,
    pub require_pinned_digest: bool,
    pub require_network_policy: bool,
    pub keep_namespace: bool,
    pub receipt_output_path: Option<PathBuf>,
}

/// Receipt recorded after a gated live smoke pass + confirmed namespace cleanup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveK3sSmokeReport {
    pub namespace: String,
    pub release: String,
    pub hello_service: String,
    pub hello_status: String,
    pub health_report: HelmServiceHealthReport,
    pub cleanup_confirmed: bool,
}

/// Tier-4 live smoke task orchestrated strictly over typed `IoClient` ports.
pub struct LiveK3sSmokeTask<K, H, P> {
    helm_config: HelmConfig,
    k3s: K,
    helm: H,
    http: P,
    fs: Arc<dyn FsOps>,
}

impl<K, H, P> LiveK3sSmokeTask<K, H, P> {
    pub fn new(helm_config: HelmConfig, k3s: K, helm: H, http: P, fs: Arc<dyn FsOps>) -> Self {
        Self {
            helm_config,
            k3s,
            helm,
            http,
            fs,
        }
    }
}

impl<K, H, P> Task for LiveK3sSmokeTask<K, H, P>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError> + Clone,
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError> + Clone,
    P: IoClient<Request = HttpProbeRequest, Response = HttpProbeResponse, Error = K8sError>,
{
    type Input = LiveK3sSmokeInput;
    type Output = LiveK3sSmokeReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        if !input.opt_in_live_cluster {
            return Err(K8sError::Admission(
                "live k3s smoke requires explicit opt_in_live_cluster = true".into(),
            ));
        }
        validate_dns_label("release", &input.release)?;
        validate_dns_label("namespace", &input.namespace)?;
        let _ = validate_chart_path(&self.helm_config.chart_root, &input.chart_dir)?;
        if let Some(path) = &input.receipt_output_path {
            validate_no_parent_traversal("receipt_output_path", path)?;
        }

        // 1. Static Tier-3 Helm contract gate first (never touches cluster if contract fails).
        let contract = HelmContractCheckTask::new(self.helm_config.clone(), self.helm.clone())
            .run(HelmContractCheckInput {
                release: input.release.clone(),
                chart_dir: input.chart_dir.clone(),
                namespace: input.namespace.clone(),
                values_files: input.values_files.clone(),
                set_values: input.set_values.clone(),
                set_string_values: input.set_string_values.clone(),
                require_pinned_digest: input.require_pinned_digest,
                require_network_policy: input.require_network_policy,
            })?;

        // 2. Verify cluster has at least one Ready node before creating isolated namespace.
        let nodes_resp = self.k3s.execute(K3sRequest::KubectlGet {
            resource: "nodes".to_string(),
            namespace: None,
            all_namespaces: false,
            selector: None,
            output: Some(KubectlOutput::Json),
        })?;
        if nodes_resp.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "kubectl get nodes".to_string(),
                exit_code: nodes_resp.exit_code,
                stderr: nodes_resp.stderr,
            });
        }
        let nodes = parse_nodes_json(&nodes_resp.stdout_str())?;
        if !nodes.iter().any(|n| n.ready) {
            return Err(K8sError::NotReady("no Ready node found in cluster".into()));
        }

        // 3. Create isolated timestamped namespace.
        let ns_resp = self.k3s.execute(K3sRequest::KubectlCreateNamespace {
            namespace: input.namespace.clone(),
            dry_run_client: false,
        })?;
        if ns_resp.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "kubectl create namespace".to_string(),
                exit_code: ns_resp.exit_code,
                stderr: ns_resp.stderr,
            });
        }

        // Execute post-namespace steps and ALWAYS run cleanup unless keep_namespace is set.
        let inner = self.run_deployed_checks(
            &input,
            &contract.deployment_name,
            contract.release_id.as_deref(),
        );
        let cleanup_confirmed = if input.keep_namespace {
            false
        } else {
            self.cleanup_namespace(&input)?
        };

        let (hello_service, hello_status, health_report) = inner?;
        let report = LiveK3sSmokeReport {
            namespace: input.namespace,
            release: input.release,
            hello_service,
            hello_status,
            health_report,
            cleanup_confirmed,
        };
        if let Some(path) = input.receipt_output_path {
            let bytes = serde_json::to_vec_pretty(&report)
                .map_err(|e| K8sError::Parse(format!("serialize smoke receipt: {e}")))?;
            self.fs.write_bytes(path, bytes)?;
        }
        Ok(report)
    }
}

impl<K, H, P> LiveK3sSmokeTask<K, H, P>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError> + Clone,
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError> + Clone,
    P: IoClient<Request = HttpProbeRequest, Response = HttpProbeResponse, Error = K8sError>,
{
    fn run_deployed_checks(
        &self,
        input: &LiveK3sSmokeInput,
        deployment: &str,
        release_id: Option<&str>,
    ) -> Result<(String, String, HelmServiceHealthReport), K8sError> {
        HelmUpgradeInstallTask::new(self.helm_config.clone(), self.helm.clone()).run(
            HelmUpgradeInstallInput {
                release: input.release.clone(),
                chart_dir: input.chart_dir.clone(),
                namespace: input.namespace.clone(),
                values_files: input.values_files.clone(),
                set_values: input.set_values.clone(),
                set_string_values: input.set_string_values.clone(),
                dry_run: false,
                atomic: false,
                wait: true,
                timeout_secs: input.wait_timeout_secs,
                create_namespace: false,
            },
        )?;

        let wait_resp = self.k3s.execute(K3sRequest::KubectlWait {
            namespace: input.namespace.clone(),
            target: format!("deployment/{deployment}"),
            condition: "condition=Available".to_string(),
            timeout_secs: input.wait_timeout_secs,
        })?;
        if wait_resp.exit_code != 0 {
            return Err(K8sError::NotReady(format!(
                "deployment wait failed (exit {}): {}",
                wait_resp.exit_code,
                wait_resp.stderr.trim()
            )));
        }

        let healthz = self.http.execute(HttpProbeRequest {
            host: input.probe_host.clone(),
            port: input.probe_port,
            path: "/healthz".to_string(),
            timeout_ms: input.probe_timeout_ms,
        })?;
        if healthz.status_code != 200 {
            return Err(K8sError::HttpProbe(format!(
                "GET /healthz returned HTTP {}",
                healthz.status_code
            )));
        }

        let readyz = self.http.execute(HttpProbeRequest {
            host: input.probe_host.clone(),
            port: input.probe_port,
            path: "/readyz".to_string(),
            timeout_ms: input.probe_timeout_ms,
        })?;
        if readyz.status_code != 200 {
            return Err(K8sError::HttpProbe(format!(
                "GET /readyz returned HTTP {}",
                readyz.status_code
            )));
        }

        let hello = self.http.execute(HttpProbeRequest {
            host: input.probe_host.clone(),
            port: input.probe_port,
            path: "/hello".to_string(),
            timeout_ms: input.probe_timeout_ms,
        })?;
        if hello.status_code != 200 {
            return Err(K8sError::HttpProbe(format!(
                "GET /hello returned HTTP {}",
                hello.status_code
            )));
        }
        let hello_json: JsonValue = serde_json::from_str(&hello.body)
            .map_err(|e| K8sError::Parse(format!("GET /hello JSON: {e}")))?;
        if release_id.is_some() && hello_json["release_id"].as_str() != release_id {
            return Err(K8sError::HttpProbe(
                "hello response identifies a different release".into(),
            ));
        }
        let hello_service = hello_json["service"]
            .as_str()
            .ok_or_else(|| K8sError::Parse("GET /hello missing `service` field".into()))?
            .to_string();
        let hello_status = hello_json["status"]
            .as_str()
            .ok_or_else(|| K8sError::Parse("GET /hello missing `status` field".into()))?
            .to_string();
        if hello_status != "ok" {
            return Err(K8sError::HttpProbe(format!(
                "GET /hello status must be `ok`, got `{hello_status}`"
            )));
        }

        let health_report = HelmServiceHealthTask::new(self.helm.clone(), self.k3s.clone()).run(
            HelmServiceHealthInput {
                release: input.release.clone(),
                namespace: input.namespace.clone(),
                label_selector: None,
            },
        )?;
        if health_report.health.status != "healthy" {
            return Err(K8sError::NotReady(format!(
                "deployed service health degraded: {}",
                health_report.health.failed_checks.join(", ")
            )));
        }

        Ok((hello_service, hello_status, health_report))
    }

    fn cleanup_namespace(&self, input: &LiveK3sSmokeInput) -> Result<bool, K8sError> {
        let uninstall = self.helm.execute(HelmRequest::Uninstall {
            release: input.release.clone(),
            namespace: input.namespace.clone(),
            ignore_not_found: true,
            wait: true,
            timeout_secs: input.wait_timeout_secs,
        });
        let delete_ns = self.k3s.execute(K3sRequest::KubectlDeleteNamespace {
            namespace: input.namespace.clone(),
            wait: true,
            timeout_secs: input.wait_timeout_secs,
        });

        let uninstall_ok = matches!(&uninstall, Ok(r) if r.exit_code == 0);
        let delete_ok = matches!(&delete_ns, Ok(r) if r.exit_code == 0);
        if !uninstall_ok || !delete_ok {
            return Err(K8sError::CleanupFailed(format!(
                "uninstall={:?}, delete_namespace={:?}",
                uninstall.map(|r| r.exit_code),
                delete_ns.map(|r| r.exit_code)
            )));
        }
        Ok(true)
    }
}
