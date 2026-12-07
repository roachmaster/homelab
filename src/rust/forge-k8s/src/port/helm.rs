//! Typed `helm` CLI port and the production process-backed client.

use super::process_exit_code;
use crate::config::HelmConfig;
use crate::error::K8sError;
use crate::helm::args::build_helm_process_request;
use forge_clients::process::ProcessOps;
use forge_core::io_client::IoClient;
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

impl IoClient for CliHelmClient {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let proc_req = build_helm_process_request(&self.config, &request)?;
        let resp = self.proc.execute(proc_req)?;
        Ok(HelmResponse {
            exit_code: process_exit_code(&resp),
            stdout: String::from_utf8_lossy(&resp.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&resp.stderr).into_owned(),
        })
    }
}
