//! Static Helm contract verification task (Tier 3, behavioral port of `helm-contract.sh`).

use crate::config::HelmConfig;
use crate::error::K8sError;
use crate::helm::parse::parse_rendered_documents;
use crate::port::{HelmRequest, HelmResponse};
use crate::validation::{validate_chart_path, validate_dns_label, validate_pinned_image_digest};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value as YamlValue;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Input for `helm.contract_check`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmContractCheckInput {
    pub release: String,
    pub chart_dir: PathBuf,
    pub namespace: String,
    pub values_files: Vec<PathBuf>,
    pub set_values: BTreeMap<String, String>,
    pub set_string_values: BTreeMap<String, String>,
    pub require_pinned_digest: bool,
    pub require_network_policy: bool,
}

impl HelmContractCheckInput {
    pub fn for_chart(
        release: impl Into<String>,
        chart_dir: impl Into<PathBuf>,
        namespace: impl Into<String>,
    ) -> Self {
        Self {
            release: release.into(),
            chart_dir: chart_dir.into(),
            namespace: namespace.into(),
            values_files: Vec::new(),
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
            require_pinned_digest: true,
            require_network_policy: true,
        }
    }
}

/// Verified summary returned by `helm.contract_check` when all checks pass.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelmContractReport {
    pub release: String,
    pub namespace: String,
    pub document_count: usize,
    pub deployment_name: String,
    pub service_name: String,
    pub contract_configmap_name: String,
    #[serde(default)]
    pub release_id: Option<String>,
    pub image: String,
    pub has_network_policy: bool,
}

fn verify_rendered_contract(
    docs: &[YamlValue],
    require_pinned_digest: bool,
    require_network_policy: bool,
) -> Result<(String, String, String, Option<String>, String, bool), Vec<String>> {
    let mut violations = Vec::new();
    let mut deployment_name = None;
    let mut service_name = None;
    let mut service_account_sa = false;
    let mut contract_cm_name = None;
    let mut release_id = None;
    let mut has_network_policy = false;
    let mut observed_image = String::new();

    for doc in docs {
        let kind = doc.get("kind").and_then(YamlValue::as_str).unwrap_or("");
        let name = doc
            .get("metadata")
            .and_then(|m| m.get("name"))
            .and_then(YamlValue::as_str)
            .unwrap_or("unnamed")
            .to_string();
        match kind {
            "ServiceAccount" => {
                let automount = doc
                    .get("automountServiceAccountToken")
                    .and_then(YamlValue::as_bool);
                if automount == Some(false) {
                    service_account_sa = true;
                } else {
                    violations.push(format!(
                        "ServiceAccount `{name}` must set automountServiceAccountToken: false"
                    ));
                }
            }
            "ConfigMap" => {
                let is_contract = doc
                    .get("metadata")
                    .and_then(|m| m.get("labels"))
                    .and_then(|l| l.get("forge.mission-control/contract"))
                    .and_then(YamlValue::as_str)
                    == Some("service");
                if is_contract {
                    contract_cm_name = Some(name.clone());
                    let has_ver = doc
                        .get("metadata")
                        .and_then(|m| m.get("annotations"))
                        .and_then(|a| a.get("forge.mission-control/contract-version"))
                        .and_then(YamlValue::as_str)
                        .is_some();
                    if !has_ver {
                        violations.push(format!(
                            "Contract ConfigMap `{name}` missing `forge.mission-control/contract-version` annotation"
                        ));
                    }
                    let raw_yaml = doc
                        .get("data")
                        .and_then(|d| d.get("contract.yaml"))
                        .and_then(YamlValue::as_str)
                        .unwrap_or("");
                    if raw_yaml.is_empty() {
                        violations.push(format!(
                            "Contract ConfigMap `{name}` missing `data[\"contract.yaml\"]`"
                        ));
                    } else if let Ok(parsed) = serde_yaml_ng::from_str::<YamlValue>(raw_yaml) {
                        release_id = parsed
                            .get("release")
                            .and_then(|r| r.get("release_id"))
                            .and_then(YamlValue::as_str)
                            .filter(|id| !id.is_empty())
                            .map(str::to_owned);
                        let live = parsed
                            .get("health")
                            .and_then(|h| h.get("liveness_path"))
                            .and_then(YamlValue::as_str);
                        let ready = parsed
                            .get("health")
                            .and_then(|h| h.get("readiness_path"))
                            .and_then(YamlValue::as_str);
                        if live != Some("/healthz") || ready != Some("/readyz") {
                            violations.push(format!(
                                "Contract ConfigMap `{name}` health paths must declare `/healthz` and `/readyz`"
                            ));
                        }
                    } else {
                        violations.push(format!(
                            "Contract ConfigMap `{name}` contains invalid YAML in `contract.yaml`"
                        ));
                    }
                }
            }
            "Service" => {
                let svc_type = doc
                    .get("spec")
                    .and_then(|s| s.get("type"))
                    .and_then(YamlValue::as_str)
                    .unwrap_or("");
                if svc_type != "ClusterIP" {
                    violations.push(format!(
                        "Service `{name}` must use `type: ClusterIP` (got `{svc_type}`)"
                    ));
                }
                service_name = Some(name);
            }
            "NetworkPolicy" => {
                has_network_policy = true;
            }
            "Deployment" => {
                deployment_name = Some(name.clone());
                let pod_spec = doc
                    .get("spec")
                    .and_then(|s| s.get("template"))
                    .and_then(|t| t.get("spec"));
                let Some(pod_spec) = pod_spec else {
                    violations.push(format!("Deployment `{name}` missing spec.template.spec"));
                    continue;
                };
                if pod_spec
                    .get("automountServiceAccountToken")
                    .and_then(YamlValue::as_bool)
                    != Some(false)
                {
                    violations.push(format!(
                        "Deployment `{name}` must set pod spec automountServiceAccountToken: false"
                    ));
                }
                let seccomp = pod_spec
                    .get("securityContext")
                    .and_then(|sc| sc.get("seccompProfile"))
                    .and_then(|sp| sp.get("type"))
                    .and_then(YamlValue::as_str);
                if seccomp != Some("RuntimeDefault") {
                    violations.push(format!(
                        "Deployment `{name}` must declare seccompProfile.type: RuntimeDefault"
                    ));
                }
                if pod_spec
                    .get("securityContext")
                    .and_then(|sc| sc.get("runAsNonRoot"))
                    .and_then(YamlValue::as_bool)
                    != Some(true)
                {
                    violations.push(format!(
                        "Deployment `{name}` must declare pod securityContext.runAsNonRoot: true"
                    ));
                }

                let containers = pod_spec
                    .get("containers")
                    .and_then(YamlValue::as_sequence)
                    .cloned()
                    .unwrap_or_default();
                if containers.is_empty() {
                    violations.push(format!("Deployment `{name}` declares zero containers"));
                }
                for c in containers {
                    let cname = c
                        .get("name")
                        .and_then(YamlValue::as_str)
                        .unwrap_or("container");
                    let image = c.get("image").and_then(YamlValue::as_str).unwrap_or("");
                    if observed_image.is_empty() {
                        observed_image = image.to_string();
                    }
                    if image.is_empty() {
                        violations.push(format!("Container `{cname}` missing `image`"));
                    } else if require_pinned_digest {
                        if let Err(K8sError::ContractViolation(errs)) =
                            validate_pinned_image_digest(image)
                        {
                            violations.extend(errs);
                        }
                    } else if image.contains(":latest") {
                        violations.push(format!("Container `{cname}` must not use `:latest` tag"));
                    }

                    let sc = c.get("securityContext");
                    if sc
                        .and_then(|s| s.get("allowPrivilegeEscalation"))
                        .and_then(YamlValue::as_bool)
                        != Some(false)
                    {
                        violations.push(format!(
                            "Container `{cname}` must set allowPrivilegeEscalation: false"
                        ));
                    }
                    if sc
                        .and_then(|s| s.get("readOnlyRootFilesystem"))
                        .and_then(YamlValue::as_bool)
                        != Some(true)
                    {
                        violations.push(format!(
                            "Container `{cname}` must set readOnlyRootFilesystem: true"
                        ));
                    }
                    if sc
                        .and_then(|s| s.get("runAsNonRoot"))
                        .and_then(YamlValue::as_bool)
                        != Some(true)
                    {
                        violations.push(format!("Container `{cname}` must set runAsNonRoot: true"));
                    }
                    let has_resources = c
                        .get("resources")
                        .and_then(|r| r.as_mapping())
                        .is_some_and(|m| m.contains_key("requests") && m.contains_key("limits"));
                    if !has_resources {
                        violations.push(format!(
                            "Container `{cname}` must declare resources.requests and resources.limits"
                        ));
                    }
                    let live_path = c
                        .get("livenessProbe")
                        .and_then(|p| p.get("httpGet"))
                        .and_then(|g| g.get("path"))
                        .and_then(YamlValue::as_str);
                    if live_path != Some("/healthz") {
                        violations.push(format!(
                            "Container `{cname}` livenessProbe.httpGet.path must be `/healthz`"
                        ));
                    }
                    let ready_path = c
                        .get("readinessProbe")
                        .and_then(|p| p.get("httpGet"))
                        .and_then(|g| g.get("path"))
                        .and_then(YamlValue::as_str);
                    if ready_path != Some("/readyz") {
                        violations.push(format!(
                            "Container `{cname}` readinessProbe.httpGet.path must be `/readyz`"
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    if !service_account_sa {
        violations.push("Missing ServiceAccount with automountServiceAccountToken: false".into());
    }
    if deployment_name.is_none() {
        violations.push("Missing Deployment manifest".into());
    }
    if service_name.is_none() {
        violations.push("Missing Service manifest".into());
    }
    if contract_cm_name.is_none() {
        violations.push(
            "Missing service-contract ConfigMap labeled `forge.mission-control/contract: service`"
                .into(),
        );
    }
    if require_network_policy && !has_network_policy {
        violations.push("Missing scoped NetworkPolicy manifest".into());
    }

    if !violations.is_empty() {
        return Err(violations);
    }

    Ok((
        deployment_name.unwrap_or_default(),
        service_name.unwrap_or_default(),
        contract_cm_name.unwrap_or_default(),
        release_id,
        observed_image,
        has_network_policy,
    ))
}

/// Inspect already-rendered multi-document YAML against Forge's static Helm contract rules.
pub fn validate_rendered_manifest(
    manifest_yaml: &str,
    require_pinned_digest: bool,
    require_network_policy: bool,
) -> Result<HelmContractReport, K8sError> {
    let docs = parse_rendered_documents(manifest_yaml)?;
    match verify_rendered_contract(&docs, require_pinned_digest, require_network_policy) {
        Ok((
            deployment_name,
            service_name,
            contract_configmap_name,
            release_id,
            image,
            has_network_policy,
        )) => Ok(HelmContractReport {
            release: String::new(),
            namespace: String::new(),
            document_count: docs.len(),
            deployment_name,
            service_name,
            contract_configmap_name,
            release_id,
            image,
            has_network_policy,
        }),
        Err(violations) => Err(K8sError::ContractViolation(violations)),
    }
}

/// Pure Tier-3 task running `helm lint`, `helm template`, and verifying all contract invariants.
pub struct HelmContractCheckTask<H> {
    config: HelmConfig,
    helm: H,
}

impl<H> HelmContractCheckTask<H> {
    pub fn new(config: HelmConfig, helm: H) -> Self {
        Self { config, helm }
    }
}

impl<H> Task for HelmContractCheckTask<H>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    type Input = HelmContractCheckInput;
    type Output = HelmContractReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_dns_label("release", &input.release)?;
        validate_dns_label("namespace", &input.namespace)?;
        let _ = validate_chart_path(&self.config.chart_root, &input.chart_dir)?;

        let lint = self.helm.execute(HelmRequest::Lint {
            chart_dir: input.chart_dir.clone(),
            values_files: input.values_files.clone(),
        })?;
        if lint.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm lint".to_string(),
                exit_code: lint.exit_code,
                stderr: lint.stderr,
            });
        }

        let templ = self.helm.execute(HelmRequest::Template {
            release: input.release.clone(),
            chart_dir: input.chart_dir,
            namespace: input.namespace.clone(),
            values_files: input.values_files,
            set_values: input.set_values,
            set_string_values: input.set_string_values,
        })?;
        if templ.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm template".to_string(),
                exit_code: templ.exit_code,
                stderr: templ.stderr,
            });
        }

        let mut report = validate_rendered_manifest(
            &templ.stdout,
            input.require_pinned_digest,
            input.require_network_policy,
        )?;
        report.release = input.release;
        report.namespace = input.namespace;
        Ok(report)
    }
}
