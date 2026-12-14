//! Typed `helm` CLI port and the production process-backed client.

use super::process_exit_code;
use crate::config::HelmConfig;
use crate::error::K8sError;
use crate::helm::args::{bounded_helm_process, build_helm_process_request};
use forge_clients::process::{ProcessOps, ProcessRequest};
use forge_core::io_client::IoClient;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Distinguishes local chart inspection, server preflight, and release creation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelmInstallMode {
    Inspect,
    Preflight,
    Apply,
}

/// Typed requests executed through the `helm` CLI port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelmRequest {
    Version,
    RepoAdd {
        name: String,
        url: String,
        workspace: PathBuf,
    },
    SearchRepo {
        chart: String,
        workspace: PathBuf,
    },
    Pull {
        chart: String,
        version: String,
        workspace: PathBuf,
    },
    ShowValues {
        chart: PathBuf,
    },
    Install {
        release: String,
        chart: PathBuf,
        namespace: String,
        values_file: Option<PathBuf>,
        mode: HelmInstallMode,
    },
    Lint {
        chart_dir: PathBuf,
        values_files: Vec<PathBuf>,
    },
    Template {
        release: String,
        chart_dir: PathBuf,
        namespace: String,
        values_files: Vec<PathBuf>,
        set_values: BTreeMap<String, String>,
        set_string_values: BTreeMap<String, String>,
    },
    UpgradeInstall {
        release: String,
        chart_dir: PathBuf,
        namespace: String,
        values_files: Vec<PathBuf>,
        set_values: BTreeMap<String, String>,
        set_string_values: BTreeMap<String, String>,
        dry_run: bool,
        atomic: bool,
        wait: bool,
        timeout_secs: u64,
        create_namespace: bool,
    },
    /// Render the embedded chart under the same protected-root policy as its apply.
    RuntimeSmokeTemplate {
        release: String,
        chart_dir: PathBuf,
        namespace: String,
        values: BTreeMap<String, String>,
    },
    RuntimeSmokeUpgrade {
        release: String,
        chart_dir: PathBuf,
        namespace: String,
        values: BTreeMap<String, String>,
        dry_run: bool,
    },
    Uninstall {
        release: String,
        namespace: String,
        ignore_not_found: bool,
        wait: bool,
        timeout_secs: u64,
    },
    Status {
        release: String,
        namespace: String,
    },
    List {
        namespace: String,
    },
}

/// Bounded response returned from a `HelmRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmResponse {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Production CLI-backed `helm` client built over [`ProcessOps`].
#[derive(Clone)]
pub struct CliHelmClient {
    config: HelmConfig,
    proc: Arc<dyn ProcessOps>,
}

impl std::fmt::Debug for CliHelmClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CliHelmClient")
            .field("chart_root", &self.config.chart_root)
            .finish_non_exhaustive()
    }
}

impl CliHelmClient {
    pub fn new(config: HelmConfig, proc: Arc<dyn ProcessOps>) -> Self {
        Self { config, proc }
    }

    pub fn config(&self) -> &HelmConfig {
        &self.config
    }
}

#[derive(Deserialize)]
struct UpgradeRender {
    #[serde(default)]
    manifest: String,
}

impl CliHelmClient {
    fn prepare_recreate_deployments(
        &self,
        mut render: ProcessRequest,
        release: &str,
        namespace: &str,
    ) -> Result<(), K8sError> {
        // Use Helm's upgrade renderer so lookup, existing release values, and
        // .Release.IsUpgrade match the actual apply.
        render.argv.extend(["--output", "json"].map(String::from));
        let rendered = self.proc.execute(render)?;
        if process_exit_code(&rendered) != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm upgrade (strategy inspection)".into(),
                exit_code: process_exit_code(&rendered),
                stderr: String::from_utf8_lossy(&rendered.stderr).into_owned(),
            });
        }
        if rendered.stdout_truncated {
            return Err(K8sError::Parse(
                "Helm upgrade inspection exceeded capture limit".into(),
            ));
        }
        let rendered: UpgradeRender = serde_json::from_slice(&rendered.stdout)
            .map_err(|_| K8sError::Parse("invalid Helm upgrade inspection output".into()))?;
        for doc in serde_yaml_ng::Deserializer::from_str(&rendered.manifest) {
            let doc = serde_yaml_ng::Value::deserialize(doc)
                .map_err(|_| K8sError::Parse("invalid Helm upgrade manifest".into()))?;
            if doc["apiVersion"].as_str() != Some("apps/v1")
                || doc["kind"].as_str() != Some("Deployment")
                || doc["spec"]["strategy"]["type"].as_str() != Some("Recreate")
            {
                continue;
            }
            let name = doc["metadata"]["name"]
                .as_str()
                .ok_or_else(|| K8sError::Parse("Recreate Deployment missing name".into()))?;
            let target_ns = doc["metadata"]["namespace"].as_str().unwrap_or(namespace);
            crate::validation::validate_dns_label("deployment", name)?;
            crate::validation::validate_dns_label("deployment namespace", target_ns)?;
            if target_ns != namespace {
                return Err(K8sError::Validation(
                    "Recreate Deployment is outside the admitted Helm namespace".into(),
                ));
            }
            self.prepare_recreate_deployment(release, namespace, name)?;
        }
        Ok(())
    }

    fn prepare_recreate_deployment(
        &self,
        release: &str,
        namespace: &str,
        name: &str,
    ) -> Result<(), K8sError> {
        let output = self.deployment_command(
            namespace,
            &[
                "get",
                "deployment.apps",
                name,
                "--ignore-not-found",
                "--output=json",
            ],
        )?;
        if output.is_empty() {
            return Ok(());
        }
        let live: Value = serde_json::from_slice(&output)
            .map_err(|_| K8sError::Parse("invalid live Deployment JSON".into()))?;
        let annotations = &live["metadata"]["annotations"];
        if live["spec"]["strategy"]["type"] != "RollingUpdate"
            || annotations["meta.helm.sh/release-name"] != release
            || annotations["meta.helm.sh/release-namespace"] != namespace
        {
            return Ok(());
        }
        let resource_version = live["metadata"]["resourceVersion"]
            .as_str()
            .ok_or_else(|| K8sError::Parse("live Deployment missing resourceVersion".into()))?;
        let patch = json!({
            "metadata": {"resourceVersion": resource_version},
            "spec": {"strategy": {"type": "Recreate", "rollingUpdate": null}},
        });
        self.deployment_command(
            namespace,
            &[
                "patch",
                "deployment.apps",
                name,
                "--type=merge",
                "--patch",
                &patch.to_string(),
            ],
        )?;
        Ok(())
    }

    fn deployment_command(&self, namespace: &str, args: &[&str]) -> Result<Vec<u8>, K8sError> {
        // Helm-specific overrides could otherwise make kubectl target a
        // different cluster or identity from the inspected Helm upgrade.
        let helm_only_overrides = [
            "HELM_KUBEAPISERVER",
            "HELM_KUBECAFILE",
            "HELM_KUBETLS_SERVER_NAME",
            "HELM_KUBETOKEN",
            "HELM_KUBEASUSER",
            "HELM_KUBEASGROUPS",
            "HELM_KUBEINSECURE_SKIP_TLS_VERIFY",
        ];
        if helm_only_overrides
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
        {
            return Err(K8sError::Validation(
                "Deployment strategy inspection requires cluster authentication and TLS settings in kubeconfig".into(),
            ));
        }
        let mut argv = vec!["kubectl".into(), "--namespace".into(), namespace.into()];
        if let Some(path) = &self.config.kubeconfig_path {
            argv.extend(["--kubeconfig".into(), path.to_string_lossy().into_owned()]);
        }
        let context = self.config.kube_context.clone().or_else(|| {
            std::env::var("HELM_KUBECONTEXT")
                .ok()
                .filter(|value| !value.is_empty())
        });
        if let Some(context) = context {
            argv.extend(["--context".into(), context]);
        }
        argv.extend(args.iter().map(|arg| (*arg).into()));
        let output = self
            .proc
            .execute(bounded_helm_process(&self.config, argv))?;
        let exit_code = process_exit_code(&output);
        if exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: format!("kubectl {} deployment strategy", args[0]),
                exit_code,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            });
        }
        if output.stdout_truncated {
            return Err(K8sError::Parse(
                "Deployment lookup exceeded capture limit".into(),
            ));
        }
        Ok(output.stdout)
    }
}

impl IoClient for CliHelmClient {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let proc_req = build_helm_process_request(&self.config, &request)?;
        if let HelmRequest::UpgradeInstall {
            release,
            namespace,
            dry_run: false,
            ..
        } = &request
        {
            let mut inspection = request.clone();
            if let HelmRequest::UpgradeInstall {
                dry_run,
                atomic,
                wait,
                ..
            } = &mut inspection
            {
                *dry_run = true;
                *atomic = false;
                *wait = false;
            }
            let render = build_helm_process_request(&self.config, &inspection)?;
            self.prepare_recreate_deployments(render, release, namespace)?;
        }
        let resp = self.proc.execute(proc_req)?;
        Ok(HelmResponse {
            exit_code: process_exit_code(&resp),
            stdout: String::from_utf8_lossy(&resp.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&resp.stderr).into_owned(),
        })
    }
}
