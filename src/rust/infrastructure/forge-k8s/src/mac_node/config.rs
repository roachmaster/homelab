//! Pure typed startup configuration for the Forge Mac Node (`mac-mini`) egress server.

use crate::error::K8sError;
use crate::validation::{validate_dns_label, validate_https_url, validate_safe_token};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

pub const DEFAULT_MAC_NODE_NAME: &str = "mac-mini";
pub const DEFAULT_MAC_EGRESS_NAMESPACE: &str = "mac-egress";
pub const DEFAULT_NODE_LEASE_NAMESPACE: &str = "kube-node-lease";
pub const DEFAULT_OUTBOX_DIR: &str = "/Volumes/ForgeSSD/ide/bundles";
pub const DEFAULT_QUARANTINE_DIR: &str = "/Volumes/ForgeSSD/ide/quarantine/empty-verify.git";
pub const DEFAULT_KNOWN_HOSTS_PATH: &str = "/etc/ssh/ssh_known_hosts";

pub const LABEL_FORGE_NODE: &str = "forge/node";
pub const LABEL_FORGE_EGRESS: &str = "forge/egress";
pub const EGRESS_GOOGLE_DRIVE: &str = "google-drive";

pub const TAINT_DEDICATED_KEY: &str = "dedicated";
pub const TAINT_DEDICATED_VALUE: &str = "mac-egress";
pub const TAINT_DEDICATED_EFFECT: &str = "NoSchedule";

pub const ANNOTATION_EGRESS_REPOS: &str = "forge.mac-egress/repos";
pub const ENV_EGRESS_REPOS: &str = "FORGE_EGRESS_REPOS";

/// Declared Kubernetes `Node` capacity for the thin Mac egress node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacNodeCapacity {
    #[serde(default = "default_cpu_capacity")]
    pub cpu: String,
    #[serde(default = "default_memory_capacity")]
    pub memory: String,
    #[serde(default = "default_pods_capacity")]
    pub pods: String,
}

impl Default for MacNodeCapacity {
    fn default() -> Self {
        Self {
            cpu: default_cpu_capacity(),
            memory: default_memory_capacity(),
            pods: default_pods_capacity(),
        }
    }
}

/// Per-repository egress configuration with an explicit Mac-local SSH deploy key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacRepoEgressConfig {
    /// Short repository slug (RFC-1123 DNS label, e.g. `homelab`, `software-rf`).
    pub name: String,
    /// SSH upstream URL (e.g. `git@github.com:roachmaster/homelab.git`).
    pub remote_url: String,
    /// Mac-local bare/mirror repository directory outside `outbox_dir`.
    pub mirror_path: PathBuf,
    /// Required Mac-local SSH private deploy key path (never stored in cluster or Drive outbox).
    pub ssh_deploy_key_path: PathBuf,
    /// Explicit Mac-local `known_hosts` file used under cleared environment execution.
    #[serde(default = "default_known_hosts_path")]
    pub known_hosts_path: PathBuf,
}

/// Validated startup configuration for the thin native macOS egress node process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacNodeConfig {
    /// HTTPS URL of the K3s API server (e.g. `https://192.168.4.162:6443`).
    #[serde(default = "default_api_server_url")]
    pub api_server_url: String,
    /// Explicit Mac-local PEM certificate bundle verifying the K3s API server TLS chain.
    pub ca_cert_path: PathBuf,
    /// Explicit Mac-local file containing the node's scoped Kubernetes bearer token.
    pub bearer_token_path: PathBuf,
    /// Registered Kubernetes Node name (`mac-mini`).
    #[serde(default = "default_mac_node_name")]
    pub node_name: String,
    /// Namespace watched for assigned egress pods (`mac-egress`).
    #[serde(default = "default_egress_namespace")]
    pub egress_namespace: String,
    /// Namespace holding `coordination.k8s.io/v1` NodeLease objects (`kube-node-lease`).
    #[serde(default = "default_lease_namespace")]
    pub lease_namespace: String,
    /// Google Drive synced outbox folder (`/Volumes/ForgeSSD/ide/bundles`).
    #[serde(default = "default_outbox_dir")]
    pub outbox_dir: PathBuf,
    /// Empty bare git directory outside `outbox_dir` used to verify bundles in isolation.
    #[serde(default = "default_quarantine_dir")]
    pub quarantine_dir: PathBuf,
    /// Explicit path to `git` executable on the Mac host.
    #[serde(default = "default_git_program")]
    pub git_program: String,
    /// Explicit path to `ssh` executable on the Mac host.
    #[serde(default = "default_ssh_program")]
    pub ssh_program: String,
    /// Host CPU architecture reported on the Kubernetes Node (`arm64` or `amd64`).
    #[serde(default = "default_arch")]
    pub arch: String,
    /// NodeLease `leaseDurationSeconds` advertised to Kubernetes.
    #[serde(default = "default_lease_duration_secs")]
    pub lease_duration_secs: i32,
    /// Cadence in seconds between NodeLease renewals and pod watch polls.
    #[serde(default = "default_heartbeat_interval_secs")]
    pub heartbeat_interval_secs: u64,
    /// Per-request HTTPS timeout in seconds against the K3s API server.
    #[serde(default = "default_request_timeout_secs")]
    pub request_timeout_secs: u64,
    /// Per-invocation bounded timeout in seconds for `git fetch` / `bundle` / `verify`.
    #[serde(default = "default_git_timeout_secs")]
    pub git_timeout_secs: u64,
    /// Maximum git bundle byte size captured during `git bundle create`.
    #[serde(default = "default_max_bundle_bytes")]
    pub max_bundle_bytes: usize,
    /// Declared Node resource capacity.
    #[serde(default)]
    pub capacity: MacNodeCapacity,
    /// Configured repositories eligible for Google Drive bundle egress on this node.
    pub repos: Vec<MacRepoEgressConfig>,
}

fn default_cpu_capacity() -> String {
    "2".to_string()
}

fn default_memory_capacity() -> String {
    "4Gi".to_string()
}

fn default_pods_capacity() -> String {
    "4".to_string()
}

fn default_known_hosts_path() -> PathBuf {
    PathBuf::from(DEFAULT_KNOWN_HOSTS_PATH)
}

fn default_api_server_url() -> String {
    "https://192.168.4.162:6443".to_string()
}

fn default_mac_node_name() -> String {
    DEFAULT_MAC_NODE_NAME.to_string()
}

fn default_egress_namespace() -> String {
    DEFAULT_MAC_EGRESS_NAMESPACE.to_string()
}

fn default_lease_namespace() -> String {
    DEFAULT_NODE_LEASE_NAMESPACE.to_string()
}

fn default_outbox_dir() -> PathBuf {
    PathBuf::from(DEFAULT_OUTBOX_DIR)
}

fn default_quarantine_dir() -> PathBuf {
    PathBuf::from(DEFAULT_QUARANTINE_DIR)
}

fn default_git_program() -> String {
    "/usr/bin/git".to_string()
}

fn default_ssh_program() -> String {
    "/usr/bin/ssh".to_string()
}

fn default_arch() -> String {
    "arm64".to_string()
}

fn default_lease_duration_secs() -> i32 {
    40
}

fn default_heartbeat_interval_secs() -> u64 {
    10
}

fn default_request_timeout_secs() -> u64 {
    15
}

fn default_git_timeout_secs() -> u64 {
    120
}

fn default_max_bundle_bytes() -> usize {
    128 * 1024 * 1024
}

/// Enforce normalized absolute paths containing only `[A-Za-z0-9._/-]` so paths
/// used in `GIT_SSH_COMMAND` and filesystem roots have zero shell or traversal ambiguity.
pub(crate) fn validate_strict_abs_path(field: &str, path: &Path) -> Result<(), K8sError> {
    let raw = path.to_str().ok_or_else(|| {
        K8sError::Config(format!("{field} must be valid UTF-8"))
    })?;
    if raw.is_empty() || !path.is_absolute() {
        return Err(K8sError::Config(format!(
            "{field} `{raw}` must be a non-empty absolute path"
        )));
    }
    if raw.len() > 1 && raw.ends_with('/') {
        return Err(K8sError::Config(format!(
            "{field} `{raw}` must not end with a trailing slash"
        )));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
    {
        return Err(K8sError::Config(format!(
            "{field} `{raw}` contains characters outside [A-Za-z0-9._/-]"
        )));
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(K8sError::Config(format!(
            "{field} `{raw}` must not contain `.` or `..` segments"
        )));
    }
    Ok(())
}

fn validate_outside_outbox(field: &str, path: &Path, outbox_dir: &Path) -> Result<(), K8sError> {
    validate_strict_abs_path(field, path)?;
    if path.starts_with(outbox_dir) || outbox_dir.starts_with(path) {
        return Err(K8sError::Config(format!(
            "{field} `{}` must not overlap Google Drive outbox `{}`",
            path.display(),
            outbox_dir.display()
        )));
    }
    Ok(())
}

fn validate_ssh_remote_url(field: &str, url: &str) -> Result<(), K8sError> {
    validate_safe_token(field, url).map_err(|e| K8sError::Config(e.to_string()))?;
    let valid_scp = url.starts_with("git@")
        && url
            .split_once(':')
            .is_some_and(|(host, repo)| host.len() > 4 && !repo.is_empty() && !repo.starts_with('/'));
    let valid_ssh = url.starts_with("ssh://git@") && url.len() > "ssh://git@x/y".len();
    if !(valid_scp || valid_ssh) {
        return Err(K8sError::Config(format!(
            "{field} `{url}` must be an SSH git remote (`git@host:owner/repo.git` or `ssh://git@host/owner/repo.git`)"
        )));
    }
    Ok(())
}

impl MacNodeConfig {
    /// Parse and validate `MacNodeConfig` from YAML text without performing any I/O.
    pub fn from_yaml_str(raw: &str) -> Result<Self, K8sError> {
        let cfg: Self = serde_yaml_ng::from_str(raw)
            .map_err(|e| K8sError::Config(format!("invalid mac-node YAML config: {e}")))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Pure freeze-time validation of `MacNodeConfig`. Performs zero I/O.
    pub fn validate(&self) -> Result<(), K8sError> {
        validate_https_url("mac_node.api_server_url", &self.api_server_url)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        if self.api_server_url.ends_with('/') {
            return Err(K8sError::Config(
                "mac_node.api_server_url must not end with `/`".into(),
            ));
        }
        validate_dns_label("mac_node.node_name", &self.node_name)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        validate_dns_label("mac_node.egress_namespace", &self.egress_namespace)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        validate_dns_label("mac_node.lease_namespace", &self.lease_namespace)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        if self.egress_namespace == self.lease_namespace {
            return Err(K8sError::Config(
                "mac_node.egress_namespace and lease_namespace must be distinct".into(),
            ));
        }

        validate_strict_abs_path("mac_node.outbox_dir", &self.outbox_dir)?;
        validate_outside_outbox("mac_node.ca_cert_path", &self.ca_cert_path, &self.outbox_dir)?;
        validate_outside_outbox(
            "mac_node.bearer_token_path",
            &self.bearer_token_path,
            &self.outbox_dir,
        )?;
        validate_outside_outbox(
            "mac_node.quarantine_dir",
            &self.quarantine_dir,
            &self.outbox_dir,
        )?;
        validate_strict_abs_path("mac_node.git_program", Path::new(&self.git_program))?;
        validate_strict_abs_path("mac_node.ssh_program", Path::new(&self.ssh_program))?;

        if !matches!(self.arch.as_str(), "arm64" | "amd64") {
            return Err(K8sError::Config(format!(
                "mac_node.arch `{}` must be `arm64` or `amd64`",
                self.arch
            )));
        }
        if !(10..=300).contains(&self.lease_duration_secs) {
            return Err(K8sError::Config(
                "mac_node.lease_duration_secs must be between 10 and 300".into(),
            ));
        }
        if self.heartbeat_interval_secs == 0
            || self.heartbeat_interval_secs >= self.lease_duration_secs as u64
        {
            return Err(K8sError::Config(
                "mac_node.heartbeat_interval_secs must be >= 1 and < lease_duration_secs".into(),
            ));
        }
        if self.request_timeout_secs == 0 || self.request_timeout_secs > 120 {
            return Err(K8sError::Config(
                "mac_node.request_timeout_secs must be between 1 and 120".into(),
            ));
        }
        if self.git_timeout_secs == 0 || self.git_timeout_secs > 600 {
            return Err(K8sError::Config(
                "mac_node.git_timeout_secs must be between 1 and 600".into(),
            ));
        }
        if !(1024..=(512 * 1024 * 1024)).contains(&self.max_bundle_bytes) {
            return Err(K8sError::Config(
                "mac_node.max_bundle_bytes must be between 1024 and 536870912".into(),
            ));
        }

        validate_safe_token("mac_node.capacity.cpu", &self.capacity.cpu)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        validate_safe_token("mac_node.capacity.memory", &self.capacity.memory)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        validate_safe_token("mac_node.capacity.pods", &self.capacity.pods)
            .map_err(|e| K8sError::Config(e.to_string()))?;

        if self.repos.is_empty() {
            return Err(K8sError::Config(
                "mac_node.repos must declare at least one repository".into(),
            ));
        }
        let mut names = BTreeSet::new();
        let mut mirrors = BTreeSet::new();
        for repo in &self.repos {
            validate_dns_label("mac_node.repos[].name", &repo.name)
                .map_err(|e| K8sError::Config(e.to_string()))?;
            if !names.insert(repo.name.as_str()) {
                return Err(K8sError::Config(format!(
                    "duplicate repository `{}` in mac_node.repos",
                    repo.name
                )));
            }
            validate_ssh_remote_url("mac_node.repos[].remote_url", &repo.remote_url)?;
            validate_outside_outbox(
                "mac_node.repos[].mirror_path",
                &repo.mirror_path,
                &self.outbox_dir,
            )?;
            if !mirrors.insert(repo.mirror_path.as_path()) {
                return Err(K8sError::Config(format!(
                    "duplicate mirror_path `{}` in mac_node.repos",
                    repo.mirror_path.display()
                )));
            }
            if repo.mirror_path == self.quarantine_dir {
                return Err(K8sError::Config(format!(
                    "repo `{}` mirror_path must not equal quarantine_dir",
                    repo.name
                )));
            }
            validate_outside_outbox(
                "mac_node.repos[].ssh_deploy_key_path",
                &repo.ssh_deploy_key_path,
                &self.outbox_dir,
            )?;
            validate_outside_outbox(
                "mac_node.repos[].known_hosts_path",
                &repo.known_hosts_path,
                &self.outbox_dir,
            )?;
        }
        Ok(())
    }

    /// Look up a configured repository by slug.
    pub fn repo(&self, name: &str) -> Option<&MacRepoEgressConfig> {
        self.repos.iter().find(|r| r.name == name)
    }
}
