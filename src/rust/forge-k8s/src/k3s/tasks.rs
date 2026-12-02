//! Synchronous k3s & Helm-CLI bootstrap and inspection [`Task`] implementations.
//!
//! Each task decomposes the corresponding Mission Control bootstrap script into
//! explicit Rust steps over typed `IoClient` ports (`K3sRequest`, `FsOps`,
//! `Sleeper`), with zero shell scripts or `sh -c` wrappers.

use crate::config::K3sConfig;
use crate::error::K8sError;
use crate::k3s::parse::{parse_namespaces_json, parse_nodes_json, rewrite_kubeconfig_host};
use crate::port::{
    HelmRequest, HelmResponse, K3sRequest, K3sResponse, KubectlOutput, Sleeper, StdSleeper,
};
use crate::validation::{
    validate_api_host, validate_dns_label, validate_https_url, validate_k3s_version,
    validate_no_parent_traversal,
};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Baseline cluster namespaces mirrored from Mission Control `namespaces.sh`.
pub const BASELINE_NAMESPACES: &[&str] = &[
    "mission-control",
    "storage",
    "database",
    "queue",
    "git",
    "cicd",
    "observability",
    "ingress",
];

fn require_ok(cmd: &str, resp: K3sResponse) -> Result<K3sResponse, K8sError> {
    if resp.exit_code == 0 {
        Ok(resp)
    } else {
        Err(K8sError::CommandFailed {
            command: cmd.to_string(),
            exit_code: resp.exit_code,
            stderr: resp.stderr,
        })
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Output report for `k3s.status` (behavioral port of `scripts/remote/.../k3s/status.sh`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct K3sStatusReport {
    pub hostname: String,
    pub systemd_status: Option<String>,
    pub nodes_wide: Option<String>,
    pub k3s_version: Option<String>,
    pub kubectl_available: bool,
    pub k3s_available: bool,
}

/// Pure task checking k3s host, systemd status, node table, and k3s version.
pub struct K3sStatusTask<K> {
    client: K,
}

impl<K> K3sStatusTask<K> {
    pub fn new(client: K) -> Self {
        Self { client }
    }
}

impl<K> Task for K3sStatusTask<K>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    type Input = ();
    type Output = K3sStatusReport;
    type Error = K8sError;

    fn run(&self, (): ()) -> Result<Self::Output, Self::Error> {
        let host_resp = require_ok("hostname", self.client.execute(K3sRequest::Hostname)?)?;
        let hostname = host_resp.stdout_str().trim().to_string();

        let systemd_status = self
            .client
            .execute(K3sRequest::SystemctlStatus {
                service: "k3s".to_string(),
            })
            .ok()
            .filter(|r| !r.stdout.is_empty() || r.exit_code == 0)
            .map(|r| r.stdout_str());

        let nodes_resp = self.client.execute(K3sRequest::KubectlGet {
            resource: "nodes".to_string(),
            namespace: None,
            all_namespaces: false,
            selector: None,
            output: Some(KubectlOutput::Wide),
        });
        let (kubectl_available, nodes_wide) = match nodes_resp {
            Ok(r) if r.exit_code == 0 => (true, Some(r.stdout_str())),
            Ok(_) | Err(_) => (false, None),
        };

        let ver_resp = self.client.execute(K3sRequest::K3sVersion);
        let (k3s_available, k3s_version) = match ver_resp {
            Ok(r) if r.exit_code == 0 => (true, Some(r.stdout_str().trim().to_string())),
            Ok(_) | Err(_) => (false, None),
        };

        Ok(K3sStatusReport {
            hostname,
            systemd_status,
            nodes_wide,
            k3s_version,
            kubectl_available,
            k3s_available,
        })
    }
}

/// Output report for `k3s.resources` (behavioral port of `resources.sh`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct K3sResourcesReport {
    pub hostname: String,
    pub nodes: String,
    pub namespaces: String,
    pub storage_classes: String,
    pub pods_all: String,
    pub services_all: String,
}

/// Pure task inspecting nodes, namespaces, storage classes, pods, and services.
pub struct K3sResourcesTask<K> {
    client: K,
}

impl<K> K3sResourcesTask<K> {
    pub fn new(client: K) -> Self {
        Self { client }
    }
}

impl<K> Task for K3sResourcesTask<K>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    type Input = ();
    type Output = K3sResourcesReport;
    type Error = K8sError;

    fn run(&self, (): ()) -> Result<Self::Output, Self::Error> {
        let hostname = require_ok("hostname", self.client.execute(K3sRequest::Hostname)?)?
            .stdout_str()
            .trim()
            .to_string();
        let nodes = require_ok(
            "kubectl get nodes",
            self.client.execute(K3sRequest::KubectlGet {
                resource: "nodes".to_string(),
                namespace: None,
                all_namespaces: false,
                selector: None,
                output: Some(KubectlOutput::Wide),
            })?,
        )?
        .stdout_str();
        let namespaces = require_ok(
            "kubectl get namespaces",
            self.client.execute(K3sRequest::KubectlGet {
                resource: "namespaces".to_string(),
                namespace: None,
                all_namespaces: false,
                selector: None,
                output: None,
            })?,
        )?
        .stdout_str();
        let storage_classes = require_ok(
            "kubectl get storageclass",
            self.client.execute(K3sRequest::KubectlGet {
                resource: "storageclass".to_string(),
                namespace: None,
                all_namespaces: false,
                selector: None,
                output: None,
            })?,
        )?
        .stdout_str();
        let pods_all = require_ok(
            "kubectl get pods -A",
            self.client.execute(K3sRequest::KubectlGet {
                resource: "pods".to_string(),
                namespace: None,
                all_namespaces: true,
                selector: None,
                output: Some(KubectlOutput::Wide),
            })?,
        )?
        .stdout_str();
        let services_all = require_ok(
            "kubectl get svc -A",
            self.client.execute(K3sRequest::KubectlGet {
                resource: "svc".to_string(),
                namespace: None,
                all_namespaces: true,
                selector: None,
                output: Some(KubectlOutput::Wide),
            })?,
        )?
        .stdout_str();

        Ok(K3sResourcesReport {
            hostname,
            nodes,
            namespaces,
            storage_classes,
            pods_all,
            services_all,
        })
    }
}

/// Input for `k3s.namespaces`. When `namespaces` is empty, uses [`BASELINE_NAMESPACES`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct K3sNamespacesInput {
    pub namespaces: Vec<String>,
}

/// Output report for `k3s.namespaces` (behavioral port of `namespaces.sh`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct K3sNamespacesReport {
    pub hostname: String,
    pub applied: Vec<String>,
    pub cluster_namespaces: Vec<String>,
}

/// Pure task idempotently rendering & applying baseline cluster namespaces without shell pipes.
pub struct K3sNamespacesTask<K> {
    client: K,
}

impl<K> K3sNamespacesTask<K> {
    pub fn new(client: K) -> Self {
        Self { client }
    }
}

impl<K> Task for K3sNamespacesTask<K>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    type Input = K3sNamespacesInput;
    type Output = K3sNamespacesReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        let targets: Vec<String> = if input.namespaces.is_empty() {
            BASELINE_NAMESPACES
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        } else {
            input.namespaces
        };
        for ns in &targets {
            validate_dns_label("namespace", ns)?;
        }

        let hostname = require_ok("hostname", self.client.execute(K3sRequest::Hostname)?)?
            .stdout_str()
            .trim()
            .to_string();

        for ns in &targets {
            let rendered = require_ok(
                "kubectl create namespace --dry-run=client",
                self.client.execute(K3sRequest::KubectlCreateNamespace {
                    namespace: ns.clone(),
                    dry_run_client: true,
                })?,
            )?;
            require_ok(
                "kubectl apply -f -",
                self.client.execute(K3sRequest::KubectlApplyManifest {
                    manifest_yaml: rendered.stdout_str(),
                })?,
            )?;
        }

        let ns_json = require_ok(
            "kubectl get namespaces -o json",
            self.client.execute(K3sRequest::KubectlGet {
                resource: "namespaces".to_string(),
                namespace: None,
                all_namespaces: false,
                selector: None,
                output: Some(KubectlOutput::Json),
            })?,
        )?;
        let cluster_namespaces = parse_namespaces_json(&ns_json.stdout_str())?;

        Ok(K3sNamespacesReport {
            hostname,
            applied: targets,
            cluster_namespaces,
        })
    }
}

/// Input for `k3s.kubeconfig` (behavioral port of `kubeconfig.sh`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct K3sKubeconfigInput {
    pub source_path: PathBuf,
    pub api_host: String,
}

/// Output for `k3s.kubeconfig`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct K3sKubeconfigReport {
    pub hostname: String,
    pub api_host: String,
    pub kubeconfig_yaml: String,
}

/// Pure task reading the cluster kubeconfig via `FsOps` and rewriting `127.0.0.1` to `api_host`.
pub struct K3sKubeconfigTask<K> {
    client: K,
    fs: Arc<dyn FsOps>,
}

impl<K> K3sKubeconfigTask<K> {
    pub fn new(client: K, fs: Arc<dyn FsOps>) -> Self {
        Self { client, fs }
    }
}

impl<K> Task for K3sKubeconfigTask<K>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    type Input = K3sKubeconfigInput;
    type Output = K3sKubeconfigReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_no_parent_traversal("kubeconfig.source_path", &input.source_path)?;
        validate_api_host(&input.api_host)?;
        let hostname = require_ok("hostname", self.client.execute(K3sRequest::Hostname)?)?
            .stdout_str()
            .trim()
            .to_string();
        let raw_bytes = self.fs.read_bytes(input.source_path)?;
        let raw_yaml = String::from_utf8(raw_bytes)
            .map_err(|e| K8sError::Parse(format!("kubeconfig is not valid UTF-8: {e}")))?;
        let kubeconfig_yaml = rewrite_kubeconfig_host(&raw_yaml, &input.api_host)?;
        Ok(K3sKubeconfigReport {
            hostname,
            api_host: input.api_host,
            kubeconfig_yaml,
        })
    }
}

/// Input for `k3s.install` (behavioral port of `k3s/install.sh`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct K3sInstallInput {
    pub installer_url: String,
    pub installer_sha256: Option<String>,
    pub staged_installer_path: PathBuf,
    pub version: Option<String>,
}

impl Default for K3sInstallInput {
    fn default() -> Self {
        Self {
            installer_url: "https://get.k3s.io".to_string(),
            installer_sha256: None,
            staged_installer_path: PathBuf::from("/tmp/forge-k3s-installer"),
            version: None,
        }
    }
}

/// Outcome of `k3s.install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct K3sInstallReport {
    pub hostname: String,
    pub already_installed: bool,
    pub k3s_version: String,
    pub node_name: String,
    pub ready_attempts: u32,
}

/// Pure task porting `k3s/install.sh` over `IoClient` ports without `curl | sh`.
pub struct K3sInstallTask<K> {
    config: K3sConfig,
    client: K,
    fs: Arc<dyn FsOps>,
    sleeper: Arc<dyn Sleeper>,
}

impl<K> K3sInstallTask<K> {
    pub fn new(config: K3sConfig, client: K, fs: Arc<dyn FsOps>) -> Self {
        Self::with_sleeper(config, client, fs, Arc::new(StdSleeper))
    }

    pub fn with_sleeper(
        config: K3sConfig,
        client: K,
        fs: Arc<dyn FsOps>,
        sleeper: Arc<dyn Sleeper>,
    ) -> Self {
        Self {
            config,
            client,
            fs,
            sleeper,
        }
    }
}

impl<K> Task for K3sInstallTask<K>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    type Input = K3sInstallInput;
    type Output = K3sInstallReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_https_url("installer_url", &input.installer_url)?;
        validate_no_parent_traversal("staged_installer_path", &input.staged_installer_path)?;
        if let Some(version) = &input.version {
            validate_k3s_version(version)?;
        }
        if input.installer_sha256.as_ref().is_some_and(|digest| {
            digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return Err(K8sError::Validation(
                "installer SHA-256 must contain 64 hex digits".into(),
            ));
        }

        let hostname = require_ok("hostname", self.client.execute(K3sRequest::Hostname)?)?
            .stdout_str()
            .trim()
            .to_string();

        if !self.fs.is_dir(self.config.data_dir.clone())? {
            return Err(K8sError::NotReady(format!(
                "required data directory `{}` does not exist",
                self.config.data_dir.display()
            )));
        }

        let installed = if let FsResponse::OptPath(Some(_)) = self
            .fs
            .execute(FsRequest::FindExecutable("k3s".to_string()))?
        {
            let version = self.installed_version(input.version.as_deref())?;
            match self.service_status()?.exit_code {
                0 => Some(version),
                3 => {
                    self.enable_and_start()?;
                    Some(version)
                }
                // systemctl status reports 4 when the unit does not exist.
                4 => None,
                _ => {
                    return Err(K8sError::NotReady(
                        "cannot determine k3s service state".into(),
                    ))
                }
            }
        } else {
            None
        };
        if installed.is_none() {
            self.install(&input)?;
        }
        let ready_attempts = self.wait_for_node()?;
        let already_installed = installed.is_some();
        let k3s_version = match installed {
            Some(version) => version,
            None => self.installed_version(input.version.as_deref())?,
        };
        Ok(K3sInstallReport {
            hostname,
            already_installed,
            k3s_version,
            node_name: self.config.node_name.clone(),
            ready_attempts,
        })
    }
}

impl<K> K3sInstallTask<K>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    fn installed_version(&self, expected: Option<&str>) -> Result<String, K8sError> {
        let version = require_ok(
            "k3s --version",
            self.client.execute(K3sRequest::K3sVersion)?,
        )?
        .stdout_str()
        .trim()
        .to_string();
        if let Some(expected) = expected {
            if version.split_whitespace().nth(2) != Some(expected) {
                return Err(K8sError::NotReady(format!(
                    "expected k3s {expected}, found {version}"
                )));
            }
        }
        Ok(version)
    }

    fn install(&self, input: &K3sInstallInput) -> Result<(), K8sError> {
        let fetched = require_ok(
            "curl installer",
            self.client.execute(K3sRequest::FetchUrl {
                url: input.installer_url.clone(),
            })?,
        )?;
        if let Some(expected_sha) = &input.installer_sha256 {
            let actual = sha256_hex(&fetched.stdout);
            if actual != expected_sha.to_ascii_lowercase() {
                return Err(K8sError::Validation(format!(
                    "installer sha256 mismatch: expected {expected_sha}, got {actual}"
                )));
            }
        }
        self.fs
            .write_bytes(input.staged_installer_path.clone(), fetched.stdout)?;
        require_ok(
            "run k3s installer",
            self.client.execute(K3sRequest::RunK3sInstaller {
                installer_path: input.staged_installer_path.clone(),
                version: input.version.clone(),
                write_kubeconfig_mode: self.config.kubeconfig_mode.clone(),
                node_name: self.config.node_name.clone(),
            })?,
        )?;
        self.enable_and_start()
    }

    fn service_status(&self) -> Result<K3sResponse, K8sError> {
        self.client.execute(K3sRequest::SystemctlStatus {
            service: "k3s".to_string(),
        })
    }

    fn enable_and_start(&self) -> Result<(), K8sError> {
        require_ok(
            "systemctl enable --now k3s",
            self.client.execute(K3sRequest::SystemctlEnableAndStart {
                service: "k3s".to_string(),
            })?,
        )?;
        Ok(())
    }

    fn wait_for_node(&self) -> Result<u32, K8sError> {
        for attempt in 1..=self.config.max_readiness_attempts {
            if let Ok(resp) = self.client.execute(K3sRequest::KubectlGet {
                resource: "nodes".to_string(),
                namespace: None,
                all_namespaces: false,
                selector: None,
                output: Some(KubectlOutput::Json),
            }) {
                if resp.exit_code == 0 {
                    if let Ok(nodes) = parse_nodes_json(&resp.stdout_str()) {
                        if nodes
                            .iter()
                            .any(|n| n.name == self.config.node_name && n.ready)
                        {
                            return Ok(attempt);
                        }
                    }
                }
            }
            if attempt < self.config.max_readiness_attempts && self.config.readiness_poll_secs > 0 {
                self.sleeper
                    .sleep(Duration::from_secs(self.config.readiness_poll_secs));
            }
        }

        let journal = self
            .client
            .execute(K3sRequest::JournalTail {
                service: "k3s".to_string(),
                lines: 100,
            })
            .ok()
            .map(|r| r.stdout_str())
            .unwrap_or_default();
        Err(K8sError::NotReady(format!(
            "k3s node `{}` did not become Ready after {} attempts; journal: {}",
            self.config.node_name,
            self.config.max_readiness_attempts,
            journal.trim()
        )))
    }
}

/// Input for `helm.install_cli` (behavioral port of `install-helm.sh`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelmInstallCliInput {
    pub gpg_key_url: String,
    pub keyring_path: PathBuf,
    pub apt_list_path: PathBuf,
    pub apt_repo_line: String,
}

impl Default for HelmInstallCliInput {
    fn default() -> Self {
        Self {
            gpg_key_url: "https://packages.buildkite.com/helm-linux/helm-debian/gpgkey"
                .to_string(),
            keyring_path: PathBuf::from("/usr/share/keyrings/helm.gpg"),
            apt_list_path: PathBuf::from("/etc/apt/sources.list.d/helm-stable-debian.list"),
            apt_repo_line: "deb [signed-by=/usr/share/keyrings/helm.gpg] https://packages.buildkite.com/helm-linux/helm-debian/any/ any main\n".to_string(),
        }
    }
}

/// Outcome of `helm.install_cli`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelmInstallCliReport {
    pub hostname: String,
    pub helm_version: String,
}

/// Pure task porting `install-helm.sh` cleanly over `K3sRequest` + `HelmRequest` (no shell pipeline).
pub struct HelmInstallCliTask<K, H> {
    k3s: K,
    helm: H,
}

impl<K, H> HelmInstallCliTask<K, H> {
    pub fn new(k3s: K, helm: H) -> Self {
        Self { k3s, helm }
    }
}

impl<K, H> Task for HelmInstallCliTask<K, H>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    type Input = HelmInstallCliInput;
    type Output = HelmInstallCliReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        validate_https_url("gpg_key_url", &input.gpg_key_url)?;
        validate_no_parent_traversal("keyring_path", &input.keyring_path)?;
        validate_no_parent_traversal("apt_list_path", &input.apt_list_path)?;
        if input.apt_repo_line.contains('\0') {
            return Err(K8sError::Validation("apt_repo_line contains NUL".into()));
        }

        let hostname = require_ok("hostname", self.k3s.execute(K3sRequest::Hostname)?)?
            .stdout_str()
            .trim()
            .to_string();
        require_ok("apt-get update", self.k3s.execute(K3sRequest::AptUpdate)?)?;
        require_ok(
            "apt-get install prereqs",
            self.k3s.execute(K3sRequest::AptInstall {
                packages: vec![
                    "curl".to_string(),
                    "gpg".to_string(),
                    "apt-transport-https".to_string(),
                ],
            })?,
        )?;
        let armored = require_ok(
            "curl helm gpgkey",
            self.k3s.execute(K3sRequest::FetchUrl {
                url: input.gpg_key_url,
            })?,
        )?;
        let dearmored = require_ok(
            "gpg --dearmor",
            self.k3s.execute(K3sRequest::GpgDearmor {
                armored_key: armored.stdout,
            })?,
        )?;
        require_ok(
            "sudo tee keyring",
            self.k3s.execute(K3sRequest::WritePrivilegedFile {
                path: input.keyring_path,
                content: dearmored.stdout,
            })?,
        )?;
        require_ok(
            "sudo tee apt source",
            self.k3s.execute(K3sRequest::WritePrivilegedFile {
                path: input.apt_list_path,
                content: input.apt_repo_line.into_bytes(),
            })?,
        )?;
        require_ok(
            "apt-get update (helm)",
            self.k3s.execute(K3sRequest::AptUpdate)?,
        )?;
        require_ok(
            "apt-get install helm",
            self.k3s.execute(K3sRequest::AptInstall {
                packages: vec!["helm".to_string()],
            })?,
        )?;

        let ver = self.helm.execute(HelmRequest::Version)?;
        if ver.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "helm version".to_string(),
                exit_code: ver.exit_code,
                stderr: ver.stderr,
            });
        }
        Ok(HelmInstallCliReport {
            hostname,
            helm_version: ver.stdout.trim().to_string(),
        })
    }
}
