//! Read-only deployed Helm service health task (behavioral port of `helm-service-health.sh`).

use crate::error::K8sError;
use crate::helm::parse::{parse_helm_status_json, HelmReleaseStatus};
use crate::k3s::parse::{
    parse_deployments_json, parse_pods_json, parse_service_contracts_json,
    parse_services_and_endpoints_json, DeploymentSummary, PodSummary, ServiceContractSummary,
    ServiceSummary,
};
use crate::port::{HelmRequest, HelmResponse, K3sRequest, K3sResponse, KubectlOutput};
use crate::validation::{validate_dns_label, validate_label_selector};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use serde::{Deserialize, Serialize};

/// Input for `k3s.service_health`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmServiceHealthInput {
    pub release: String,
    pub namespace: String,
    pub label_selector: Option<String>,
}

/// Overall verdict matching Mission Control `forge-helm-service-health/v1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthVerdict {
    pub status: String,
    pub failed_checks: Vec<String>,
}

/// Read-only structured health report for a deployed Helm release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelmServiceHealthReport {
    pub schema_version: String,
    pub context: String,
    pub namespace: String,
    pub release: String,
    pub selector: String,
    pub helm: HelmReleaseStatus,
    pub service_contracts: Vec<ServiceContractSummary>,
    pub deployments: Vec<DeploymentSummary>,
    pub pods: Vec<PodSummary>,
    pub services: Vec<ServiceSummary>,
    pub health: HealthVerdict,
}

/// Read-only task reading Helm status + Kubernetes resources over injected ports.
pub struct HelmServiceHealthTask<H, K> {
    helm: H,
    k3s: K,
}

impl<H, K> HelmServiceHealthTask<H, K> {
    pub fn new(helm: H, k3s: K) -> Self {
        Self { helm, k3s }
    }
}

fn ok_k3s(cmd: &str, r: K3sResponse) -> Result<String, K8sError> {
    if r.exit_code == 0 {
        Ok(r.stdout_str())
    } else {
        Err(K8sError::CommandFailed {
            command: cmd.to_string(),
            exit_code: r.exit_code,
            stderr: r.stderr,
        })
    }
}

impl<H, K> Task for HelmServiceHealthTask<H, K>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    type Input = HelmServiceHealthInput;
    type Output = HelmServiceHealthReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_dns_label("release", &input.release)?;
        validate_dns_label("namespace", &input.namespace)?;
        let selector = input
            .label_selector
            .unwrap_or_else(|| format!("app.kubernetes.io/instance={}", input.release));
        validate_label_selector(&selector)?;

        let helm_resp = self.helm.execute(HelmRequest::Status {
            release: input.release.clone(),
            namespace: input.namespace.clone(),
        })?;
        if helm_resp.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm status".to_string(),
                exit_code: helm_resp.exit_code,
                stderr: helm_resp.stderr,
            });
        }
        let helm_status = parse_helm_status_json(&helm_resp.stdout)?;

        let context = ok_k3s(
            "kubectl config current-context",
            self.k3s.execute(K3sRequest::KubectlCurrentContext)?,
        )?
        .trim()
        .to_string();

        let dep_json = ok_k3s(
            "kubectl get deployments",
            self.k3s.execute(K3sRequest::KubectlGet {
                resource: "deployments".to_string(),
                namespace: Some(input.namespace.clone()),
                all_namespaces: false,
                selector: Some(selector.clone()),
                output: Some(KubectlOutput::Json),
            })?,
        )?;
        let pods_json = ok_k3s(
            "kubectl get pods",
            self.k3s.execute(K3sRequest::KubectlGet {
                resource: "pods".to_string(),
                namespace: Some(input.namespace.clone()),
                all_namespaces: false,
                selector: Some(selector.clone()),
                output: Some(KubectlOutput::Json),
            })?,
        )?;
        let svc_json = ok_k3s(
            "kubectl get services",
            self.k3s.execute(K3sRequest::KubectlGet {
                resource: "services".to_string(),
                namespace: Some(input.namespace.clone()),
                all_namespaces: false,
                selector: Some(selector.clone()),
                output: Some(KubectlOutput::Json),
            })?,
        )?;
        let ep_json = ok_k3s(
            "kubectl get endpoints",
            self.k3s.execute(K3sRequest::KubectlGet {
                resource: "endpoints".to_string(),
                namespace: Some(input.namespace.clone()),
                all_namespaces: false,
                selector: Some(selector.clone()),
                output: Some(KubectlOutput::Json),
            })?,
        )?;
        let cm_json = ok_k3s(
            "kubectl get configmaps",
            self.k3s.execute(K3sRequest::KubectlGet {
                resource: "configmaps".to_string(),
                namespace: Some(input.namespace.clone()),
                all_namespaces: false,
                selector: Some(selector.clone()),
                output: Some(KubectlOutput::Json),
            })?,
        )?;

        let deployments = parse_deployments_json(&dep_json)?;
        let pods = parse_pods_json(&pods_json)?;
        let services = parse_services_and_endpoints_json(&svc_json, &ep_json)?;
        let service_contracts = parse_service_contracts_json(&cm_json)?;

        let mut failed_checks = Vec::new();
        if helm_status.status != "deployed" {
            failed_checks.push(format!("helm/status-{}", helm_status.status));
        }
        if deployments.is_empty() {
            failed_checks.push("workloads/empty".to_string());
        }
        for d in &deployments {
            if !d.healthy {
                failed_checks.push(format!("deployment/{}", d.name));
            }
        }
        if pods.is_empty() {
            failed_checks.push("pods/empty".to_string());
        }
        for p in &pods {
            if !p.healthy {
                failed_checks.push(format!("pod/{}", p.name));
            }
        }
        for s in &services {
            if s.ready_endpoints.is_empty() {
                failed_checks.push(format!("service/{}/no-ready-endpoints", s.name));
            }
        }
        if service_contracts.is_empty() {
            failed_checks.push("contract/missing-configmap".to_string());
        }

        let status = if failed_checks.is_empty() {
            "healthy".to_string()
        } else {
            "degraded".to_string()
        };

        Ok(HelmServiceHealthReport {
            schema_version: "forge-helm-service-health/v1".to_string(),
            context,
            namespace: input.namespace,
            release: input.release,
            selector,
            helm: helm_status,
            service_contracts,
            deployments,
            pods,
            services,
            health: HealthVerdict {
                status,
                failed_checks,
            },
        })
    }
}
