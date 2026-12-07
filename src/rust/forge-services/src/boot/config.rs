//! Typed startup configuration and errors for `forge-services`.

use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};

/// Pure startup configuration for `forge-services`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub unit_root: PathBuf,
    pub inventory_path: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            unit_root: PathBuf::from("/etc/systemd/system"),
            inventory_path: PathBuf::from("/etc/homelab-forge/services.yaml"),
        }
    }
}

impl Config {
    pub fn new(unit_root: impl Into<PathBuf>, inventory_path: impl Into<PathBuf>) -> Self {
        Self {
            unit_root: unit_root.into(),
            inventory_path: inventory_path.into(),
        }
    }

    /// Pure configuration validation without filesystem or subprocess I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        for (label, path) in [
            ("unit_root", &self.unit_root),
            ("inventory_path", &self.inventory_path),
        ] {
            if !path.is_absolute()
                || path.as_os_str().is_empty()
                || path.components().any(|c| c == Component::ParentDir)
            {
                return Err(BootError::Configuration(format!(
                    "{label} must be an absolute path without parent segments"
                )));
            }
        }
        Ok(())
    }
}

/// Typed startup failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "services configuration error: {msg}"),
            Self::Registration(err) => write!(f, "services registration error: {err}"),
            Self::Construction(msg) => write!(f, "services construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}
