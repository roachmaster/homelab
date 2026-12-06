//! A K3s workload Service and its existing Cloudflare tunnel route.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use forge_clients::fs::FsOps;
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::K8sError;
use crate::mcp_release::{invalid, read_json, small_file};
use crate::port::{K3sRequest, K3sResponse, KubectlOutput};
use crate::validation::validate_dns_label;

pub(crate) const DISPATCH: &str = "/forge/v1/dispatch";
pub(crate) const MCP_PORT: u16 = 8791;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanInput {
    pub file: PathBuf,
    pub check_cluster: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub hostname: String,
    pub path: String,
    pub namespace: String,
    pub service: String,
    pub origin: String,
    pub fallback_origin: String,
    pub address_status: AddressStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressStatus {
    Unchecked,
    Available,
    AssignedToTarget,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Values {
    load_balancer: Declaration,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Declaration {
    provider: String,
    hostname: String,
    path: String,
    fallback_origin: String,
    service: Service,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Service {
    namespace: String,
    release: String,
    port: u16,
    #[serde(rename = "clusterIP")]
    cluster_ip: Ipv4Addr,
}

impl Declaration {
    pub(crate) fn load(
        fs: &dyn FsOps,
        file: &Path,
        allowed_namespaces: &[String],
    ) -> Result<Report, K8sError> {
        let values: Values = serde_yaml_ng::from_slice(&small_file(fs, file, 32 * 1024)?)
            .map_err(|_| invalid("invalid loadBalancer declaration"))?;
        values.load_balancer.plan(allowed_namespaces)
    }

    fn plan(self, allowed_namespaces: &[String]) -> Result<Report, K8sError> {
        validate_dns_label("namespace", &self.service.namespace)?;
        validate_dns_label("release", &self.service.release)?;
        let service = format!("{}-gateway", self.service.release);
        validate_dns_label("gateway service", &service)?;
        if !allowed_namespaces.contains(&self.service.namespace) {
            return Err(K8sError::Admission(
                "load balancer target namespace is not allowed".into(),
            ));
        }
        let fallback = self
            .fallback_origin
            .parse::<ureq::http::Uri>()
            .map_err(|_| invalid("invalid loadBalancer fallbackOrigin"))?;
        if self.provider != "cloudflare-tunnel"
            || self.path != DISPATCH
            || self.service.port != MCP_PORT
            || !self.service.cluster_ip.is_private()
            || !matches!(fallback.host(), Some("127.0.0.1" | "localhost" | "[::1]"))
            || fallback.scheme_str() != Some("http")
            || fallback.port_u16() != Some(MCP_PORT)
            || fallback
                .authority()
                .is_some_and(|value| value.as_str().contains('@'))
            || fallback.path() != "/"
            || fallback.query().is_some()
            || self.fallback_origin.contains('#')
            || self.hostname.len() > 253
            || !self.hostname.contains('.')
            || self
                .hostname
                .split('.')
                .any(|part| validate_dns_label("hostname", part).is_err())
        {
            return Err(invalid(
                "loadBalancer must reuse the private MCP gateway and fallback on port 8791",
            ));
        }
        Ok(Report {
            hostname: self.hostname,
            path: self.path,
            namespace: self.service.namespace,
            service,
            origin: format!("http://{}:{}", self.service.cluster_ip, MCP_PORT),
            fallback_origin: self.fallback_origin,
            address_status: AddressStatus::Unchecked,
        })
    }
}

pub(crate) fn plan(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    input: PlanInput,
    allowed_namespaces: &[String],
) -> Result<Report, K8sError> {
    let mut report = Declaration::load(fs, &input.file, allowed_namespaces)?;
    if input.check_cluster {
        let cidrs = inventory(k3s, "servicecidrs", false)?;
        let ip = origin_ip(&report)?;
        if !service_network_contains(&cidrs, ip) {
            return Err(invalid(
                "declared gateway IP is outside the K3s Service CIDRs",
            ));
        }
        report.address_status = address_status(&report, &inventory(k3s, "services", true)?)?;
    }
    Ok(report)
}

fn inventory(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    resource: &str,
    all_namespaces: bool,
) -> Result<Value, K8sError> {
    let response = k3s.execute(K3sRequest::KubectlGet {
        resource: resource.into(),
        namespace: None,
        all_namespaces,
        selector: None,
        output: Some(KubectlOutput::Json),
    })?;
    if response.exit_code != 0 {
        return Err(K8sError::NotReady(format!(
            "unable to inspect K3s {resource}"
        )));
    }
    read_json(&response.stdout)
}

fn origin_ip(report: &Report) -> Result<Ipv4Addr, K8sError> {
    report
        .origin
        .strip_prefix("http://")
        .and_then(|origin| origin.split_once(':'))
        .and_then(|(ip, _)| ip.parse().ok())
        .ok_or_else(|| invalid("invalid load balancer origin"))
}

fn service_network_contains(inventory: &Value, ip: Ipv4Addr) -> bool {
    inventory["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|cidr| cidr["metadata"]["deletionTimestamp"].is_null())
        .flat_map(|cidr| cidr["spec"]["cidrs"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .any(|cidr| {
            let Some((base, prefix)) = cidr.split_once('/') else {
                return false;
            };
            let (Ok(base), Ok(prefix)) = (base.parse::<Ipv4Addr>(), prefix.parse::<u32>()) else {
                return false;
            };
            if prefix > 32 {
                return false;
            }
            let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
            u32::from(ip) & mask == u32::from(base) & mask
        })
}

pub(crate) fn verify_gateway_service(
    service: &Value,
    ip: Ipv4Addr,
    hostname: &str,
) -> Result<(), K8sError> {
    let observed_ip = service
        .pointer("/spec/clusterIP")
        .and_then(Value::as_str)
        .and_then(|value| value.parse::<Ipv4Addr>().ok());
    if observed_ip != Some(ip)
        || service.pointer("/spec/type").and_then(Value::as_str) != Some("ClusterIP")
        || service
            .pointer("/spec/selector/forge-role")
            .and_then(Value::as_str)
            != Some("gateway")
        || service
            .pointer("/metadata/annotations/forge.thedevex.com~1cloudflare-hostname")
            .and_then(Value::as_str)
            != Some(hostname)
        || !service
            .pointer("/spec/ports")
            .and_then(Value::as_array)
            .is_some_and(|ports| {
                ports.iter().any(|port| {
                    port["port"] == MCP_PORT
                        && port["name"] == "http"
                        && port["targetPort"] == "http"
                })
            })
    {
        return Err(invalid(
            "expected the declared Forge MCP gateway ClusterIP and HTTP port 8791",
        ));
    }
    Ok(())
}

fn address_status(report: &Report, services: &Value) -> Result<AddressStatus, K8sError> {
    let ip = origin_ip(report)?;
    let ip_text = ip.to_string();
    let mut status = AddressStatus::Available;
    let items = services["items"]
        .as_array()
        .ok_or_else(|| K8sError::Parse("K3s Service inventory has no items".into()))?;
    for service in items {
        let is_target = service["metadata"]["name"] == report.service
            && service["metadata"]["namespace"] == report.namespace;
        let has_ip = service["spec"]["clusterIP"] == ip_text
            || service["spec"]["clusterIPs"].as_array().is_some_and(|ips| {
                ips.iter()
                    .any(|value| value.as_str() == Some(ip_text.as_str()))
            });
        if !is_target && has_ip {
            return Err(invalid(
                "declared gateway IP is assigned to another K3s Service",
            ));
        }
        if is_target {
            verify_gateway_service(service, ip, &report.hostname)?;
            status = AddressStatus::AssignedToTarget;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn checked_in_values() -> Values {
        serde_yaml_ng::from_str(include_str!(
            "../../../../src/resources/deploy/k8s/environments/mission-control/mcp-postgres.yaml"
        ))
        .unwrap()
    }

    #[test]
    fn validates_the_checked_in_port_and_exact_dispatch_path() {
        let namespaces = ["database".into()];
        let plan = checked_in_values().load_balancer.plan(&namespaces).unwrap();
        assert_eq!(plan.path, DISPATCH);
        assert_eq!(plan.service, "forge-mcp-postgres-gateway");
        assert_eq!(plan.origin, "http://10.43.0.241:8791");
        let mut wrong = checked_in_values().load_balancer;
        wrong.service.port = 5432;
        assert!(wrong.plan(&namespaces).is_err());
        let mut wrong = checked_in_values().load_balancer;
        wrong.path = "/mcp".into();
        assert!(wrong.plan(&namespaces).is_err());
    }

    #[test]
    fn checks_cluster_cidrs_and_rejects_addresses_owned_by_another_service() {
        let report = checked_in_values()
            .load_balancer
            .plan(&["database".into()])
            .unwrap();
        let cidrs = json!({"items":[{"spec":{"cidrs":["fd00::/112","10.43.0.0/16"]}}]});
        assert!(service_network_contains(
            &cidrs,
            origin_ip(&report).unwrap()
        ));
        assert!(!service_network_contains(
            &cidrs,
            "10.44.0.241".parse().unwrap()
        ));
        assert_eq!(
            address_status(&report, &json!({"items":[]})).unwrap(),
            AddressStatus::Available
        );
        let mut inventory = json!({"items":[{
            "metadata":{"name":"other","namespace":"database","annotations":{"forge.thedevex.com/cloudflare-hostname":report.hostname}},
            "spec":{"type":"ClusterIP","clusterIP":"10.43.0.241","selector":{"forge-role":"gateway"},"ports":[
                {"name":"http","port":8791,"targetPort":"http"}
            ]}
        }]});
        assert!(address_status(&report, &inventory).is_err());
        inventory["items"][0]["metadata"]["name"] = json!(report.service);
        assert_eq!(
            address_status(&report, &inventory).unwrap(),
            AddressStatus::AssignedToTarget
        );
    }
}
