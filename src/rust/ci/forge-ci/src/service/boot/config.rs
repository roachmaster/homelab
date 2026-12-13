//! Pure startup configuration and validation for `forge-ci-service`.

use forge_ci_common::strict_json::strict_parse;
use forge_clients::fs::FsOps;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};

/// Pure configuration validation error for [`ServiceConfig`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
}

impl ConfigError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for ConfigError {}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceMode {
    #[default]
    Verification,
    Planning,
}

/// Boot-time configuration for `forge-ci-service`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceConfig {
    pub mode: ServiceMode,
    /// Installed verifier policy pin used for new verification runs.
    pub policy_sha256: String,
    /// Must be IPv4 `127.0.0.1:<port>` (port `0` allowed for ephemeral test binds).
    pub bind_addr: SocketAddr,
    /// Bearer token for authenticated API requests (at least 16 bytes, no whitespace).
    pub bearer_token: String,
    /// Persistent directory holding `ledger.json` and `runs/run-<N>.log`.
    pub state_dir: PathBuf,
    /// Verifier results directory where `<action_id>.json` receipts are checked.
    pub results_root: PathBuf,
    /// Verifier argv prefix; `<action_id>` is appended as the final argument.
    pub check_command: Vec<String>,
    /// Trusted Order-2 launcher, configured by the verification host.
    pub order2_command: Option<PathBuf>,
    /// Maximum wall-clock seconds per verification run.
    pub timeout_seconds: u64,
    /// Maximum captured output bytes kept per run log/response.
    pub max_output_bytes: usize,
    /// Aggregate byte budget for captured run logs.
    pub max_retained_log_bytes: u64,
    /// Maximum number of captured run logs kept after a run finishes.
    pub max_retained_logs: usize,
    /// Default/maximum entries returned by unbounded history queries.
    pub max_history_entries: usize,
    /// Grace window in seconds for child termination during timeout/cancel/shutdown.
    pub shutdown_grace_seconds: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfigFile {
    #[serde(default)]
    mode: ServiceMode,
    #[serde(default = "forge_ci_common::native_policy::native_policy_sha256")]
    policy_sha256: String,
    bind_addr: SocketAddr,
    state_dir: PathBuf,
    results_root: PathBuf,
    #[serde(default)]
    check_command: Vec<String>,
    #[serde(default)]
    order2_command: Option<PathBuf>,
    #[serde(default)]
    token_file: Option<PathBuf>,
    #[serde(default = "default_timeout")]
    timeout_seconds: u64,
    #[serde(default = "default_max_output")]
    max_output_bytes: usize,
    #[serde(default = "default_retained_log_bytes")]
    max_retained_log_bytes: u64,
    #[serde(default = "default_retained_logs")]
    max_retained_logs: usize,
    #[serde(default = "default_max_history")]
    max_history_entries: usize,
    #[serde(default = "default_grace")]
    shutdown_grace_seconds: u64,
}

fn default_timeout() -> u64 {
    3600
}

fn default_max_output() -> usize {
    8 * 1024 * 1024
}

fn default_retained_log_bytes() -> u64 {
    128 * 1024 * 1024
}

fn default_retained_logs() -> usize {
    32
}

fn default_max_history() -> usize {
    200
}

fn default_grace() -> u64 {
    15
}

/// Parse and validate a `forge-ci-service` JSON configuration file through the
/// same schema used by the daemon binary.
pub fn load_config_file(fs: &dyn FsOps, path: &Path) -> Result<ServiceConfig, ConfigError> {
    let raw = fs
        .read_bytes(path.to_path_buf())
        .map_err(|e| ConfigError::new(format!("read config: {e}")))?;
    let val =
        strict_parse(&raw).map_err(|e| ConfigError::new(format!("strict config JSON: {e}")))?;
    let file_cfg: RawConfigFile = serde_json::from_value(val)
        .map_err(|e| ConfigError::new(format!("invalid config fields: {e}")))?;
    let bearer_token = if let Some(tok_path) = file_cfg.token_file {
        let bytes = fs
            .read_bytes(tok_path)
            .map_err(|e| ConfigError::new(format!("read token_file: {e}")))?;
        String::from_utf8(bytes)
            .map_err(|_| ConfigError::new("token_file must be valid UTF-8"))?
            .trim()
            .to_string()
    } else {
        std::env::var("FORGE_CI_SERVICE_TOKEN")
            .map_err(|_| ConfigError::new("token_file or FORGE_CI_SERVICE_TOKEN is required"))?
            .trim()
            .to_string()
    };
    let cfg = ServiceConfig {
        mode: file_cfg.mode,
        policy_sha256: file_cfg.policy_sha256,
        bind_addr: file_cfg.bind_addr,
        bearer_token,
        state_dir: file_cfg.state_dir,
        results_root: file_cfg.results_root,
        check_command: file_cfg.check_command,
        order2_command: file_cfg.order2_command,
        timeout_seconds: file_cfg.timeout_seconds,
        max_output_bytes: file_cfg.max_output_bytes,
        max_retained_log_bytes: file_cfg.max_retained_log_bytes,
        max_retained_logs: file_cfg.max_retained_logs,
        max_history_entries: file_cfg.max_history_entries,
        shutdown_grace_seconds: file_cfg.shutdown_grace_seconds,
    };
    cfg.validate()?;
    Ok(cfg)
}

impl ServiceConfig {
    /// Construct a default production-shaped loopback configuration rooted at `state_dir`.
    pub fn default_for_state_dir(
        state_dir: impl Into<PathBuf>,
        bearer_token: impl Into<String>,
    ) -> Self {
        let state_dir = state_dir.into();
        let results_root = state_dir.join("results");
        Self {
            mode: ServiceMode::Verification,
            policy_sha256: forge_ci_common::native_policy::native_policy_sha256(),
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8792),
            bearer_token: bearer_token.into(),
            state_dir,
            results_root,
            order2_command: None,
            check_command: vec!["/usr/local/libexec/forge-native-ci-check".to_string()],
            timeout_seconds: 3600,
            max_output_bytes: 8 * 1024 * 1024,
            max_retained_log_bytes: default_retained_log_bytes(),
            max_retained_logs: default_retained_logs(),
            max_history_entries: 200,
            shutdown_grace_seconds: 5,
        }
    }

    /// Perform zero-I/O structural validation of every config field.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.bind_addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
            return Err(ConfigError::new(format!(
                "bind_addr {} must use loopback 127.0.0.1 only",
                self.bind_addr
            )));
        }
        if self.bearer_token.len() < 16
            || self
                .bearer_token
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(ConfigError::new(
                "bearer_token must be at least 16 non-whitespace characters",
            ));
        }
        if self.mode == ServiceMode::Verification
            && self.policy_sha256 != forge_ci_common::native_policy::peer_policy_sha256()
            && self.policy_sha256 != forge_ci_common::native_policy::native_policy_sha256()
        {
            return Err(ConfigError::new("unrecognized installed verifier policy"));
        }
        validate_abs_clean_path(&self.state_dir, "state_dir")?;
        validate_abs_clean_path(&self.results_root, "results_root")?;
        if let Some(command) = &self.order2_command {
            validate_abs_clean_path(command, "order2_command")?;
        }
        match (self.mode, self.check_command.first()) {
            (ServiceMode::Verification, Some(executable)) => {
                validate_abs_clean_path(&PathBuf::from(executable), "check_command[0]")?;
            }
            (ServiceMode::Verification, None) => {
                return Err(ConfigError::new("verification mode requires check_command"));
            }
            (ServiceMode::Planning, Some(_)) => {
                return Err(ConfigError::new(
                    "planning mode cannot configure check_command",
                ));
            }
            (ServiceMode::Planning, None) => {}
        }
        for (idx, part) in self.check_command.iter().enumerate() {
            if part.trim().is_empty() {
                return Err(ConfigError::new(format!(
                    "check_command[{idx}] must be non-empty"
                )));
            }
        }
        if !(1..=14_400).contains(&self.timeout_seconds) {
            return Err(ConfigError::new(
                "timeout_seconds must be within 1..=14400 seconds",
            ));
        }
        if !(1024..=64 * 1024 * 1024).contains(&self.max_output_bytes) {
            return Err(ConfigError::new(
                "max_output_bytes must be within 1024..=67108864",
            ));
        }
        if self.max_retained_log_bytes < self.max_output_bytes as u64
            || !(1..=10_000).contains(&self.max_retained_logs)
        {
            return Err(ConfigError::new(
                "log retention must fit one captured run and retain between 1 and 10000 logs",
            ));
        }
        if !(1..=10_000).contains(&self.max_history_entries) {
            return Err(ConfigError::new(
                "max_history_entries must be within 1..=10000",
            ));
        }
        if !(1..=60).contains(&self.shutdown_grace_seconds) {
            return Err(ConfigError::new(
                "shutdown_grace_seconds must be within 1..=60",
            ));
        }
        Ok(())
    }
}

fn validate_abs_clean_path(path: &PathBuf, field: &str) -> Result<(), ConfigError> {
    if path.as_os_str().is_empty()
        || !path.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err(ConfigError::new(format!(
            "{field} {:?} must be an absolute path without '..' segments",
            path
        )));
    }
    Ok(())
}
