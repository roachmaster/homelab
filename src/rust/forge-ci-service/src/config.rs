//! Pure startup configuration and validation for `forge-ci-service`.

use std::error::Error;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Component, PathBuf};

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

/// Boot-time configuration for `forge-ci-service`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceConfig {
    /// Must be IPv4 `127.0.0.1:<port>` (port `0` allowed for ephemeral test binds).
    pub bind_addr: SocketAddr,
    /// Bearer token required on every HTTP request (at least 16 bytes, no whitespace).
    pub bearer_token: String,
    /// Persistent directory holding `ledger.json` and `runs/run-<N>.log`.
    pub state_dir: PathBuf,
    /// Optional verifier results directory where `<action_id>.json` receipts are checked.
    pub results_root: Option<PathBuf>,
    /// Verifier argv prefix; `<action_id>` is appended as the final argument.
    pub check_command: Vec<String>,
    /// Maximum wall-clock seconds per verification run.
    pub timeout_seconds: u64,
    /// Maximum captured output bytes kept per run log/response.
    pub max_output_bytes: usize,
    /// Default/maximum entries returned by unbounded history queries.
    pub max_history_entries: usize,
    /// Grace window in seconds for child termination during timeout/cancel/shutdown.
    pub shutdown_grace_seconds: u64,
}

impl ServiceConfig {
    /// Construct a default production-shaped loopback configuration rooted at `state_dir`.
    pub fn default_for_state_dir(
        state_dir: impl Into<PathBuf>,
        bearer_token: impl Into<String>,
    ) -> Self {
        Self {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8792),
            bearer_token: bearer_token.into(),
            state_dir: state_dir.into(),
            results_root: None,
            check_command: vec!["/usr/local/libexec/forge-native-ci-check".to_string()],
            timeout_seconds: 3600,
            max_output_bytes: 8 * 1024 * 1024,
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
        validate_abs_clean_path(&self.state_dir, "state_dir")?;
        if let Some(results_root) = &self.results_root {
            validate_abs_clean_path(results_root, "results_root")?;
        }
        if self.check_command.is_empty() || self.check_command[0].trim().is_empty() {
            return Err(ConfigError::new("check_command must be non-empty"));
        }
        validate_abs_clean_path(&PathBuf::from(&self.check_command[0]), "check_command[0]")?;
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

#[cfg(test)]
#[path = "config_test.rs"]
mod tests;
