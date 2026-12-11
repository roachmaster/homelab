//! Typed startup configuration for `forge-k8s`.

use crate::error::K8sError;
use crate::validation::{validate_dns_label, validate_no_parent_traversal};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Validated startup configuration for the Kubernetes / k3s CLI client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct K3sConfig {
    /// Explicit kubeconfig path; never inferred from ambient environment inside tasks.
    #[serde(default)]
    pub kubeconfig_path: Option<PathBuf>,
    /// Explicit kubeconfig context, if selected.
    #[serde(default)]
    pub context_name: Option<String>,
    /// Default target node name for single-node k3s bootstrap.
    #[serde(default = "default_node_name")]
    pub node_name: String,
    /// Octal mode passed to `k3s server --write-kubeconfig-mode`.
    #[serde(default = "default_kubeconfig_mode")]
    pub kubeconfig_mode: String,
    /// Required host data directory verified prior to k3s install.
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    /// Bounded CLI execution timeout in seconds.
    #[serde(default = "default_command_timeout_secs")]
    pub command_timeout_secs: u64,
    /// Floor, in seconds, for one post-commit schema verify phase.
    ///
    /// The budget actually applied is the greater of this floor and
    /// `inlined_scripts * SCHEMA_VERIFY_SECS_PER_SCRIPT`, capped at 600.
    /// Provision, preflight, and migrate keep [`Self::command_timeout_secs`].
    #[serde(default = "default_schema_verify_timeout_secs")]
    pub schema_verify_timeout_secs: u64,
    /// Per-attempt kubectl request timeout passed to `--request-timeout`.
    #[serde(default = "default_request_timeout_secs")]
    pub request_timeout_secs: u64,
    /// Maximum readiness polling attempts during `k3s install`.
    #[serde(default = "default_readiness_attempts")]
    pub max_readiness_attempts: u32,
    /// Sleep interval in seconds between readiness polling attempts.
    #[serde(default = "default_readiness_poll_secs")]
    pub readiness_poll_secs: u64,
    /// Maximum stdout/stderr capture size per bounded CLI call.
    #[serde(default = "default_max_capture_bytes")]
    pub max_capture_bytes: usize,
    /// Namespaces permitted for cluster operations under `Bridge` admission.
    #[serde(default = "default_allowed_namespaces")]
    pub allowed_namespaces: Vec<String>,
}

/// Validated startup configuration for the Helm CLI client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelmConfig {
    /// Root directory containing vetted Helm charts (all relative chart paths stay under it).
    pub chart_root: PathBuf,
    /// Optional explicit kubeconfig path passed via `--kubeconfig`.
    #[serde(default)]
    pub kubeconfig_path: Option<PathBuf>,
    /// Optional explicit kubeconfig context passed via `--kube-context`.
    #[serde(default)]
    pub kube_context: Option<String>,
    /// Bounded CLI execution timeout in seconds.
    #[serde(default = "default_command_timeout_secs")]
    pub command_timeout_secs: u64,
    /// Maximum stdout/stderr capture size per bounded CLI call.
    #[serde(default = "default_max_capture_bytes")]
    pub max_capture_bytes: usize,
    /// Require an explicit `helm upgrade --install --dry-run` preflight before mutating installs.
    #[serde(default = "default_true")]
    pub require_dry_run_preflight: bool,
    /// Namespaces permitted for Helm operations under `Bridge` admission.
    #[serde(default = "default_allowed_namespaces")]
    pub allowed_namespaces: Vec<String>,
}

/// Top-level startup configuration staged at bootstrap for `forge-k8s`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct K8sConfig {
    pub k3s: K3sConfig,
    pub helm: HelmConfig,
}

fn default_node_name() -> String {
    "mission-control".to_string()
}

fn default_kubeconfig_mode() -> String {
    "600".to_string()
}

fn default_data_dir() -> PathBuf {
    PathBuf::from("/mnt/data")
}

fn default_command_timeout_secs() -> u64 {
    60
}

fn default_schema_verify_timeout_secs() -> u64 {
    DEFAULT_SCHEMA_VERIFY_TIMEOUT_SECS
}

/// Floor for a post-commit verify phase.
///
/// The 2026-12-10 pod apply was still inside verify when the shared 60s
/// subprocess budget fired at 60.019s. This floor is three times that
/// measured lower bound. The catalogue-sized allowance below can raise a
/// larger verify phase further.
pub const DEFAULT_SCHEMA_VERIFY_TIMEOUT_SECS: u64 = 180;

/// Per inlined verify script: the local upper bound of about 2s, doubled
/// so the pod-side `kubectl exec` path that overran 60s has slack.
pub const SCHEMA_VERIFY_SECS_PER_SCRIPT: u64 = 4;

fn default_request_timeout_secs() -> u64 {
    10
}

fn default_readiness_attempts() -> u32 {
    30
}

fn default_readiness_poll_secs() -> u64 {
    5
}

fn default_max_capture_bytes() -> usize {
    4 * 1024 * 1024
}

fn default_true() -> bool {
    true
}

fn default_allowed_namespaces() -> Vec<String> {
    vec![
        "mission-control".to_string(),
        "storage".to_string(),
        "database".to_string(),
        "queue".to_string(),
        "git".to_string(),
        "cicd".to_string(),
        "observability".to_string(),
        "ingress".to_string(),
    ]
}

impl Default for K3sConfig {
    fn default() -> Self {
        Self {
            kubeconfig_path: Some(PathBuf::from("/etc/rancher/k3s/k3s.yaml")),
            context_name: None,
            node_name: default_node_name(),
            kubeconfig_mode: default_kubeconfig_mode(),
            data_dir: default_data_dir(),
            command_timeout_secs: default_command_timeout_secs(),
            schema_verify_timeout_secs: default_schema_verify_timeout_secs(),
            request_timeout_secs: default_request_timeout_secs(),
            max_readiness_attempts: default_readiness_attempts(),
            readiness_poll_secs: default_readiness_poll_secs(),
            max_capture_bytes: default_max_capture_bytes(),
            allowed_namespaces: default_allowed_namespaces(),
        }
    }
}

impl K3sConfig {
    /// Pure freeze-time validation of `K3sConfig`. Performs zero I/O.
    pub fn validate(&self) -> Result<(), K8sError> {
        if let Some(path) = &self.kubeconfig_path {
            validate_no_parent_traversal("k3s.kubeconfig_path", path)
                .map_err(|e| K8sError::Config(e.to_string()))?;
        }
        if let Some(ctx) = &self.context_name {
            if ctx.is_empty() || ctx.starts_with('-') || ctx.chars().any(|c| c.is_whitespace()) {
                return Err(K8sError::Config("k3s.context_name is invalid".into()));
            }
        }
        validate_dns_label("k3s.node_name", &self.node_name)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        if self.kubeconfig_mode.len() != 3
            || !self
                .kubeconfig_mode
                .bytes()
                .all(|b| matches!(b, b'0'..=b'7'))
        {
            return Err(K8sError::Config(
                "k3s.kubeconfig_mode must be a 3-digit octal string such as 644".into(),
            ));
        }
        validate_no_parent_traversal("k3s.data_dir", &self.data_dir)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        if self.command_timeout_secs == 0 || self.command_timeout_secs > 600 {
            return Err(K8sError::Config(
                "k3s.command_timeout_secs must be between 1 and 600".into(),
            ));
        }
        if self.schema_verify_timeout_secs == 0 || self.schema_verify_timeout_secs > 600 {
            return Err(K8sError::Config(
                "k3s.schema_verify_timeout_secs must be between 1 and 600".into(),
            ));
        }
        if self.request_timeout_secs == 0 || self.request_timeout_secs > self.command_timeout_secs {
            return Err(K8sError::Config(
                "k3s.request_timeout_secs must be between 1 and command_timeout_secs".into(),
            ));
        }
        if self.max_readiness_attempts == 0 {
            return Err(K8sError::Config(
                "k3s.max_readiness_attempts must be >= 1".into(),
            ));
        }
        if self.max_capture_bytes == 0 {
            return Err(K8sError::Config("k3s.max_capture_bytes must be > 0".into()));
        }
        if self.allowed_namespaces.is_empty() {
            return Err(K8sError::Config(
                "k3s.allowed_namespaces must not be empty".into(),
            ));
        }
        for ns in &self.allowed_namespaces {
            validate_dns_label("k3s.allowed_namespaces[]", ns)
                .map_err(|e| K8sError::Config(e.to_string()))?;
        }
        Ok(())
    }

    /// Subprocess budget for one verify phase.
    ///
    /// `inlined_scripts` is the number of SQL files concatenated into that
    /// phase. Small phases stay at the configured floor. A phase whose
    /// inlined scripts exceed the floor, such as `verify-schema`, gets
    /// `SCHEMA_VERIFY_SECS_PER_SCRIPT` seconds per file instead.
    pub fn schema_verify_phase_timeout(&self, inlined_scripts: u64) -> u64 {
        let scaled = inlined_scripts.saturating_mul(SCHEMA_VERIFY_SECS_PER_SCRIPT);
        scaled.max(self.schema_verify_timeout_secs).clamp(1, 600)
    }
}

impl Default for HelmConfig {
    fn default() -> Self {
        Self {
            chart_root: PathBuf::from("src/resources/deploy/k8s/charts"),
            kubeconfig_path: Some(PathBuf::from("/etc/rancher/k3s/k3s.yaml")),
            kube_context: None,
            command_timeout_secs: default_command_timeout_secs(),
            max_capture_bytes: default_max_capture_bytes(),
            require_dry_run_preflight: true,
            allowed_namespaces: default_allowed_namespaces(),
        }
    }
}

impl HelmConfig {
    /// Pure freeze-time validation of `HelmConfig`. Performs zero I/O.
    pub fn validate(&self) -> Result<(), K8sError> {
        validate_no_parent_traversal("helm.chart_root", &self.chart_root)
            .map_err(|e| K8sError::Config(e.to_string()))?;
        if let Some(path) = &self.kubeconfig_path {
            validate_no_parent_traversal("helm.kubeconfig_path", path)
                .map_err(|e| K8sError::Config(e.to_string()))?;
        }
        if let Some(ctx) = &self.kube_context {
            if ctx.is_empty() || ctx.starts_with('-') || ctx.chars().any(|c| c.is_whitespace()) {
                return Err(K8sError::Config("helm.kube_context is invalid".into()));
            }
        }
        if self.command_timeout_secs == 0 || self.command_timeout_secs > 600 {
            return Err(K8sError::Config(
                "helm.command_timeout_secs must be between 1 and 600".into(),
            ));
        }
        if self.max_capture_bytes == 0 {
            return Err(K8sError::Config(
                "helm.max_capture_bytes must be > 0".into(),
            ));
        }
        if self.allowed_namespaces.is_empty() {
            return Err(K8sError::Config(
                "helm.allowed_namespaces must not be empty".into(),
            ));
        }
        for ns in &self.allowed_namespaces {
            validate_dns_label("helm.allowed_namespaces[]", ns)
                .map_err(|e| K8sError::Config(e.to_string()))?;
        }
        Ok(())
    }
}

impl K8sConfig {
    /// Parse and validate configuration from YAML text without performing any I/O.
    pub fn from_yaml_str(raw: &str) -> Result<Self, K8sError> {
        let cfg: Self = serde_yaml_ng::from_str(raw)
            .map_err(|e| K8sError::Config(format!("invalid k8s YAML config: {e}")))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Pure freeze-time validation of both sub-configs.
    pub fn validate(&self) -> Result<(), K8sError> {
        self.k3s.validate()?;
        self.helm.validate()?;
        Ok(())
    }
}
