//! Pure output parsers for `kubectl`, `k3s`, and kubeconfig documents.

use crate::error::K8sError;
use crate::validation::validate_api_host;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Parsed Kubernetes Node summary from `kubectl get nodes -o json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeSummary {
    pub name: String,
    pub ready: bool,
}

/// Parsed Kubernetes Deployment health summary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentSummary {
    pub name: String,
    pub desired: i64,
    pub available: i64,
    pub updated: i64,
    pub generation: i64,
    pub observed_generation: i64,
    pub healthy: bool,
}

/// Parsed Kubernetes Pod health summary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodSummary {
    pub name: String,
    pub phase: String,
    pub restarts: i64,
    pub ready_containers: usize,
    pub total_containers: usize,
    pub healthy: bool,
}

/// Parsed Kubernetes Service + Endpoints summary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceSummary {
    pub name: String,
    pub kind: String,
    pub cluster_ip: Option<String>,
    pub ports: Vec<i64>,
    pub ready_endpoints: Vec<String>,
}

/// Parsed service-contract ConfigMap summary (`forge.mission-control/contract=service`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceContractSummary {
    pub name: String,
    pub contract_version: Option<String>,
    pub contract_yaml: String,
}

fn items_array(raw: &str, context: &str) -> Result<Vec<Value>, K8sError> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| K8sError::Parse(format!("{context} JSON: {e}")))?;
    if let Some(items) = val.get("items").and_then(Value::as_array) {
        return Ok(items.clone());
    }
    if val.get("kind").and_then(Value::as_str).is_some() {
        return Ok(vec![val]);
    }
    Err(K8sError::Parse(format!(
        "{context} JSON missing `items` array"
    )))
}

/// Parse `kubectl get nodes -o json` into structured node readiness summaries.
pub fn parse_nodes_json(raw: &str) -> Result<Vec<NodeSummary>, K8sError> {
    let items = items_array(raw, "nodes")?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let name = item["metadata"]["name"]
            .as_str()
            .ok_or_else(|| K8sError::Parse("node missing metadata.name".into()))?
            .to_string();
        let ready = item["status"]["conditions"]
            .as_array()
            .map(|conds| {
                conds.iter().any(|c| {
                    c["type"].as_str() == Some("Ready") && c["status"].as_str() == Some("True")
                })
            })
            .unwrap_or(false);
        out.push(NodeSummary { name, ready });
    }
    Ok(out)
}

/// Parse `kubectl get namespaces -o json` into sorted namespace names.
pub fn parse_namespaces_json(raw: &str) -> Result<Vec<String>, K8sError> {
    let items = items_array(raw, "namespaces")?;
    let mut names = Vec::with_capacity(items.len());
    for item in items {
        let name = item["metadata"]["name"]
            .as_str()
            .ok_or_else(|| K8sError::Parse("namespace missing metadata.name".into()))?
            .to_string();
        names.push(name);
    }
    names.sort();
    Ok(names)
}

/// Parse `kubectl get deployments -o json` mirroring `helm-service-health.sh` readiness logic.
pub fn parse_deployments_json(raw: &str) -> Result<Vec<DeploymentSummary>, K8sError> {
    let items = items_array(raw, "deployments")?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let name = item["metadata"]["name"]
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        let desired = item["spec"]["replicas"].as_i64().unwrap_or(1);
        let available = item["status"]["availableReplicas"].as_i64().unwrap_or(0);
        let updated = item["status"]["updatedReplicas"].as_i64().unwrap_or(0);
        let generation = item["metadata"]["generation"].as_i64().unwrap_or(0);
        let observed_generation = item["status"]["observedGeneration"].as_i64().unwrap_or(0);
        let healthy =
            observed_generation >= generation && available == desired && updated == desired;
        out.push(DeploymentSummary {
            name,
            desired,
            available,
            updated,
            generation,
            observed_generation,
            healthy,
        });
    }
    Ok(out)
}

/// Parse `kubectl get pods -o json` mirroring `helm-service-health.sh` pod health checks.
pub fn parse_pods_json(raw: &str) -> Result<Vec<PodSummary>, K8sError> {
    let items = items_array(raw, "pods")?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let name = item["metadata"]["name"]
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        let phase = item["status"]["phase"]
            .as_str()
            .unwrap_or("Unknown")
            .to_string();
        let statuses = item["status"]["containerStatuses"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let total_containers = statuses.len();
        let ready_containers = statuses
            .iter()
            .filter(|c| c["ready"].as_bool() == Some(true))
            .count();
        let restarts: i64 = statuses
            .iter()
            .filter_map(|c| c["restartCount"].as_i64())
            .sum();
        let healthy =
            phase == "Running" && total_containers > 0 && ready_containers == total_containers;
        out.push(PodSummary {
            name,
            phase,
            restarts,
            ready_containers,
            total_containers,
            healthy,
        });
    }
    Ok(out)
}

/// Parse `kubectl get services -o json` + `kubectl get endpoints -o json` into joined service summaries.
pub fn parse_services_and_endpoints_json(
    services_raw: &str,
    endpoints_raw: &str,
) -> Result<Vec<ServiceSummary>, K8sError> {
    let services = items_array(services_raw, "services")?;
    let endpoints = items_array(endpoints_raw, "endpoints")?;
    let mut out = Vec::with_capacity(services.len());
    for svc in services {
        let name = svc["metadata"]["name"]
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        let kind = svc["spec"]["type"]
            .as_str()
            .unwrap_or("ClusterIP")
            .to_string();
        let cluster_ip = svc["spec"]["clusterIP"].as_str().map(String::from);
        let ports = svc["spec"]["ports"]
            .as_array()
            .map(|ps| ps.iter().filter_map(|p| p["port"].as_i64()).collect())
            .unwrap_or_default();

        let mut ready_endpoints = Vec::new();
        for ep in &endpoints {
            if ep["metadata"]["name"].as_str() != Some(&name) {
                continue;
            }
            if let Some(subsets) = ep["subsets"].as_array() {
                for sub in subsets {
                    if let Some(addrs) = sub["addresses"].as_array() {
                        for addr in addrs {
                            if let Some(ip) = addr["ip"].as_str() {
                                ready_endpoints.push(ip.to_string());
                            }
                        }
                    }
                }
            }
        }
        out.push(ServiceSummary {
            name,
            kind,
            cluster_ip,
            ports,
            ready_endpoints,
        });
    }
    Ok(out)
}

/// Parse `kubectl get configmaps -o json` extracting declared `forge.mission-control/contract=service` entries.
pub fn parse_service_contracts_json(raw: &str) -> Result<Vec<ServiceContractSummary>, K8sError> {
    let items = items_array(raw, "configmaps")?;
    let mut out = Vec::new();
    for cm in items {
        if cm["metadata"]["labels"]["forge.mission-control/contract"].as_str() != Some("service") {
            continue;
        }
        let name = cm["metadata"]["name"]
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        let contract_version = cm["metadata"]["annotations"]
            ["forge.mission-control/contract-version"]
            .as_str()
            .map(String::from);
        let contract_yaml = cm["data"]["contract.yaml"]
            .as_str()
            .unwrap_or("")
            .to_string();
        out.push(ServiceContractSummary {
            name,
            contract_version,
            contract_yaml,
        });
    }
    Ok(out)
}

/// Rewrite loopback `127.0.0.1` server endpoints in kubeconfig YAML to `api_host` without shell `sed`.
pub fn rewrite_kubeconfig_host(kubeconfig_yaml: &str, api_host: &str) -> Result<String, K8sError> {
    validate_api_host(api_host)?;
    if kubeconfig_yaml.trim().is_empty() {
        return Err(K8sError::Parse("kubeconfig content is empty".into()));
    }
    Ok(kubeconfig_yaml.replace("127.0.0.1", api_host))
}
