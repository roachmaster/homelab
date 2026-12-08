//! Synchronous Helm tasks: `template`, safe `upgrade_install`, `uninstall`, and `status`.

use crate::config::HelmConfig;
use crate::error::K8sError;
use crate::helm::parse::{parse_helm_status_json, parse_rendered_documents, HelmReleaseStatus};
use crate::port::{HelmRequest, HelmResponse};
use crate::validation::{validate_chart_path, validate_dns_label};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Input for `helm.template`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmTemplateInput {
    pub release: String,
    pub chart_dir: PathBuf,
    pub namespace: String,
    pub values_files: Vec<PathBuf>,
    pub set_values: BTreeMap<String, String>,
    pub set_string_values: BTreeMap<String, String>,
}

/// Output of `helm.template`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelmTemplateReport {
    pub release: String,
    pub namespace: String,
    pub document_count: usize,
    pub manifest_yaml: String,
}

/// Pure task rendering a Helm chart locally without mutating any cluster.
pub struct HelmTemplateTask<H> {
    config: HelmConfig,
    client: H,
}

impl<H> HelmTemplateTask<H> {
    pub fn new(config: HelmConfig, client: H) -> Self {
        Self { config, client }
    }
}

impl<H> Task for HelmTemplateTask<H>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    type Input = HelmTemplateInput;
    type Output = HelmTemplateReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_dns_label("release", &input.release)?;
        validate_dns_label("namespace", &input.namespace)?;
        let _ = validate_chart_path(&self.config.chart_root, &input.chart_dir)?;

        let resp = self.client.execute(HelmRequest::Template {
            release: input.release.clone(),
            chart_dir: input.chart_dir,
            namespace: input.namespace.clone(),
            values_files: input.values_files,
            set_values: input.set_values,
            set_string_values: input.set_string_values,
        })?;
        if resp.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm template".to_string(),
                exit_code: resp.exit_code,
                stderr: resp.stderr,
            });
        }
        let docs = parse_rendered_documents(&resp.stdout)?;
        Ok(HelmTemplateReport {
            release: input.release,
            namespace: input.namespace,
            document_count: docs.len(),
            manifest_yaml: resp.stdout,
        })
    }
}

/// Input for `helm.upgrade_install`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmUpgradeInstallInput {
    pub release: String,
    pub chart_dir: PathBuf,
    pub namespace: String,
    pub values_files: Vec<PathBuf>,
    pub set_values: BTreeMap<String, String>,
    pub set_string_values: BTreeMap<String, String>,
    pub dry_run: bool,
    pub atomic: bool,
    pub wait: bool,
    pub timeout_secs: u64,
    pub create_namespace: bool,
}

/// Output of `helm.upgrade_install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelmUpgradeInstallReport {
    pub release: String,
    pub namespace: String,
    pub dry_run_only: bool,
    pub preflight_executed: bool,
    pub output: String,
}

/// Pure task executing default-safe `helm upgrade --install` with optional `--dry-run` preflight.
pub struct HelmUpgradeInstallTask<H> {
    config: HelmConfig,
    client: H,
}

impl<H> HelmUpgradeInstallTask<H> {
    pub fn new(config: HelmConfig, client: H) -> Self {
        Self { config, client }
    }
}

impl<H> Task for HelmUpgradeInstallTask<H>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    type Input = HelmUpgradeInstallInput;
    type Output = HelmUpgradeInstallReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        self.run_guarded(input, || Ok(()))
    }
}

impl<H> HelmUpgradeInstallTask<H>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    /// Run the caller's final admission check after the mandatory dry run and
    /// immediately before issuing the upgrade. Dry runs have no activation.
    pub(crate) fn run_guarded(
        &self,
        input: HelmUpgradeInstallInput,
        before_apply: impl FnOnce() -> Result<(), K8sError>,
    ) -> Result<HelmUpgradeInstallReport, K8sError> {
        validate_dns_label("release", &input.release)?;
        validate_dns_label("namespace", &input.namespace)?;
        let _ = validate_chart_path(&self.config.chart_root, &input.chart_dir)?;

        let mut preflight_executed = false;
        if !input.dry_run && self.config.require_dry_run_preflight {
            preflight_executed = true;
            let preflight = self.client.execute(HelmRequest::UpgradeInstall {
                release: input.release.clone(),
                chart_dir: input.chart_dir.clone(),
                namespace: input.namespace.clone(),
                values_files: input.values_files.clone(),
                set_values: input.set_values.clone(),
                set_string_values: input.set_string_values.clone(),
                dry_run: true,
                atomic: false,
                wait: false,
                timeout_secs: input.timeout_secs,
                create_namespace: input.create_namespace,
            })?;
            if preflight.exit_code != 0 {
                return Err(K8sError::CommandFailed {
                    command: "helm upgrade --install --dry-run (preflight)".to_string(),
                    exit_code: preflight.exit_code,
                    stderr: preflight.stderr,
                });
            }
        }

        if !input.dry_run {
            before_apply()?;
        }
        let resp = self.client.execute(HelmRequest::UpgradeInstall {
            release: input.release.clone(),
            chart_dir: input.chart_dir,
            namespace: input.namespace.clone(),
            values_files: input.values_files,
            set_values: input.set_values,
            set_string_values: input.set_string_values,
            dry_run: input.dry_run,
            atomic: input.atomic,
            wait: input.wait,
            timeout_secs: input.timeout_secs,
            create_namespace: input.create_namespace,
        })?;
        if resp.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm upgrade --install".to_string(),
                exit_code: resp.exit_code,
                stderr: resp.stderr,
            });
        }
        Ok(HelmUpgradeInstallReport {
            release: input.release,
            namespace: input.namespace,
            dry_run_only: input.dry_run,
            preflight_executed,
            output: resp.stdout,
        })
    }
}

/// Input for `helm.uninstall`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmUninstallInput {
    pub release: String,
    pub namespace: String,
    pub ignore_not_found: bool,
    pub wait: bool,
    pub timeout_secs: u64,
}

/// Output of `helm.uninstall`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelmUninstallReport {
    pub release: String,
    pub namespace: String,
    pub output: String,
}

/// Pure task uninstalling a Helm release cleanly.
pub struct HelmUninstallTask<H> {
    client: H,
}

impl<H> HelmUninstallTask<H> {
    pub fn new(client: H) -> Self {
        Self { client }
    }
}

impl<H> Task for HelmUninstallTask<H>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    type Input = HelmUninstallInput;
    type Output = HelmUninstallReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_dns_label("release", &input.release)?;
        validate_dns_label("namespace", &input.namespace)?;
        let resp = self.client.execute(HelmRequest::Uninstall {
            release: input.release.clone(),
            namespace: input.namespace.clone(),
            ignore_not_found: input.ignore_not_found,
            wait: input.wait,
            timeout_secs: input.timeout_secs,
        })?;
        if resp.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm uninstall".to_string(),
                exit_code: resp.exit_code,
                stderr: resp.stderr,
            });
        }
        Ok(HelmUninstallReport {
            release: input.release,
            namespace: input.namespace,
            output: resp.stdout,
        })
    }
}

/// Input for `helm.status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmStatusInput {
    pub release: String,
    pub namespace: String,
}

/// Pure task reading and parsing `helm status <release> --output json`.
pub struct HelmStatusTask<H> {
    client: H,
}

impl<H> HelmStatusTask<H> {
    pub fn new(client: H) -> Self {
        Self { client }
    }
}

impl<H> Task for HelmStatusTask<H>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    type Input = HelmStatusInput;
    type Output = HelmReleaseStatus;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_dns_label("release", &input.release)?;
        validate_dns_label("namespace", &input.namespace)?;
        let resp = self.client.execute(HelmRequest::Status {
            release: input.release,
            namespace: input.namespace,
        })?;
        if resp.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm status".to_string(),
                exit_code: resp.exit_code,
                stderr: resp.stderr,
            });
        }
        parse_helm_status_json(&resp.stdout)
    }
}
