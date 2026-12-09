//! Pure typed startup configuration for the Forge Mac Node (`mac-mini`) egress server.

use crate::error::K8sError;
use crate::validation::{validate_dns_label, validate_https_url, validate_safe_token};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

pub const DEFAULT_MAC_NODE_NAME: &str = "mac-mini";
pub const DEFAULT_MAC_EGRESS_NAMESPACE: &str = "mac-egress";
pub const DEFAULT_NODE_LEASE_NAMESPACE: &str = "kube-node-lease";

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

/// Per-repository egress configuration with paths resolved against `MacNodeConfig` base paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacRepoEgressConfig {
    /// Short repository slug (RFC-1123 DNS label, e.g. `homelab`, `software-rf`).
    pub name: String,
    /// SSH upstream URL (e.g. `git@github.com:roachmaster/homelab.git`).
    pub remote_url: String,
    /// Bare/mirror repository path relative to `volume_base_path` (outside `outbox_dir`).
    pub mirror_path: PathBuf,
    /// Mac-local SSH private deploy key path relative to `mac_base_path` (outside `outbox_dir`).
    pub ssh_deploy_key_path: PathBuf,
    /// Mac-local `known_hosts` file path relative to `mac_base_path` used under cleared env.
    pub known_hosts_path: PathBuf,
}

/// Validated startup configuration for the thin native macOS egress node process.
///
/// Mac-local credentials (`ca_cert_path`, `bearer_token_path`, `repos[].ssh_deploy_key_path`,
/// `repos[].known_hosts_path`) are declared relative to `mac_base_path`; external volume paths
/// (`outbox_dir`, `quarantine_dir`, `repos[].mirror_path`) are declared relative to `volume_base_path`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacNodeConfig {
    /// HTTPS URL of the K3s API server (e.g. `https://192.168.4.162:6443`).
    #[serde(default = "default_api_server_url")]
    pub api_server_url: String,
    /// Absolute Mac host base path for Mac-local credentials and SSH state.
    pub mac_base_path: PathBuf,
    /// Absolute mounted external volume base path for Drive outbox, quarantine, and git mirrors.
    pub volume_base_path: PathBuf,
    /// PEM certificate bundle path relative to `mac_base_path` verifying the K3s API server TLS chain.
    pub ca_cert_path: PathBuf,
    /// File path relative to `mac_base_path` containing the node's scoped Kubernetes bearer token.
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
    /// Google Drive synced outbox folder relative to `volume_base_path`.
    pub outbox_dir: PathBuf,
    /// Empty bare git directory relative to `volume_base_path` (outside `outbox_dir`) for verification.
    pub quarantine_dir: PathBuf,
    /// Explicit path to `git` executable on the Mac host.
    pub git_program: String,
    /// Explicit path to `ssh` executable on the Mac host.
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

/// Enforce normalized relative paths containing only `[A-Za-z0-9._/-]` with normal components only.
pub(crate) fn validate_strict_rel_path(field: &str, path: &Path) -> Result<(), K8sError> {
    let raw = path.to_str().ok_or_else(|| {
        K8sError::Config(format!("{field} must be valid UTF-8"))
    })?;
    if raw.is_empty() || path.is_absolute() || raw.starts_with('/') {
        return Err(K8sError::Config(format!(
            "{field} `{raw}` must be a non-empty relative path"
        )));
    }
    if raw.ends_with('/') {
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
    if !path
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(K8sError::Config(format!(
            "{field} `{raw}` must contain only normal path segments (no `.` or `..`)"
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
    /// Resolve `ca_cert_path` beneath `mac_base_path`.
    pub fn resolved_ca_cert_path(&self) -> PathBuf {
        self.mac_base_path.join(&self.ca_cert_path)
    }

    /// Resolve `bearer_token_path` beneath `mac_base_path`.
    pub fn resolved_bearer_token_path(&self) -> PathBuf {
        self.mac_base_path.join(&self.bearer_token_path)
    }

    /// Resolve `outbox_dir` beneath `volume_base_path`.
    pub fn resolved_outbox_dir(&self) -> PathBuf {
        self.volume_base_path.join(&self.outbox_dir)
    }

    /// Resolve `quarantine_dir` beneath `volume_base_path`.
    pub fn resolved_quarantine_dir(&self) -> PathBuf {
        self.volume_base_path.join(&self.quarantine_dir)
    }

    /// Resolve a repository's `mirror_path` beneath `volume_base_path`.
    pub fn resolved_repo_mirror_path(&self, repo: &MacRepoEgressConfig) -> PathBuf {
        self.volume_base_path.join(&repo.mirror_path)
    }

    /// Resolve a repository's `ssh_deploy_key_path` beneath `mac_base_path`.
    pub fn resolved_repo_ssh_deploy_key_path(&self, repo: &MacRepoEgressConfig) -> PathBuf {
        self.mac_base_path.join(&repo.ssh_deploy_key_path)
    }

    /// Resolve a repository's `known_hosts_path` beneath `mac_base_path`.
    pub fn resolved_repo_known_hosts_path(&self, repo: &MacRepoEgressConfig) -> PathBuf {
        self.mac_base_path.join(&repo.known_hosts_path)
    }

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

        validate_strict_abs_path("mac_node.mac_base_path", &self.mac_base_path)?;
        validate_strict_abs_path("mac_node.volume_base_path", &self.volume_base_path)?;
        validate_strict_rel_path("mac_node.ca_cert_path", &self.ca_cert_path)?;
        validate_strict_rel_path("mac_node.bearer_token_path", &self.bearer_token_path)?;
        validate_strict_rel_path("mac_node.outbox_dir", &self.outbox_dir)?;
        validate_strict_rel_path("mac_node.quarantine_dir", &self.quarantine_dir)?;

        let resolved_outbox = self.resolved_outbox_dir();
        let resolved_quarantine = self.resolved_quarantine_dir();
        validate_outside_outbox(
            "mac_node.ca_cert_path",
            &self.resolved_ca_cert_path(),
            &resolved_outbox,
        )?;
        validate_outside_outbox(
            "mac_node.bearer_token_path",
            &self.resolved_bearer_token_path(),
            &resolved_outbox,
        )?;
        validate_outside_outbox(
            "mac_node.quarantine_dir",
            &resolved_quarantine,
            &resolved_outbox,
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
            validate_strict_rel_path("mac_node.repos[].mirror_path", &repo.mirror_path)?;
            validate_strict_rel_path(
                "mac_node.repos[].ssh_deploy_key_path",
                &repo.ssh_deploy_key_path,
            )?;
            validate_strict_rel_path("mac_node.repos[].known_hosts_path", &repo.known_hosts_path)?;

            let resolved_mirror = self.resolved_repo_mirror_path(repo);
            let resolved_key = self.resolved_repo_ssh_deploy_key_path(repo);
            let resolved_known_hosts = self.resolved_repo_known_hosts_path(repo);

            validate_outside_outbox(
                "mac_node.repos[].mirror_path",
                &resolved_mirror,
                &resolved_outbox,
            )?;
            if !mirrors.insert(resolved_mirror.clone()) {
                return Err(K8sError::Config(format!(
                    "duplicate mirror_path `{}` in mac_node.repos",
                    resolved_mirror.display()
                )));
            }
            if resolved_mirror == resolved_quarantine {
                return Err(K8sError::Config(format!(
                    "repo `{}` mirror_path must not equal quarantine_dir",
                    repo.name
                )));
            }
            validate_outside_outbox(
                "mac_node.repos[].ssh_deploy_key_path",
                &resolved_key,
                &resolved_outbox,
            )?;
            validate_outside_outbox(
                "mac_node.repos[].known_hosts_path",
                &resolved_known_hosts,
                &resolved_outbox,
            )?;
        }
        Ok(())
    }

    /// Look up a configured repository by slug.
    pub fn repo(&self, name: &str) -> Option<&MacRepoEgressConfig> {
        self.repos.iter().find(|r| r.name == name)
    }
}
