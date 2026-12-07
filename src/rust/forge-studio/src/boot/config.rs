//! Typed startup configuration and errors for `forge-studio::boot`.

use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};

/// Pure startup configuration for `forge-studio`.
#[derive(Clone)]
pub struct Config {
    pub dsn: String,
    pub artifact_root: PathBuf,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("dsn", &"<redacted>")
            .field("artifact_root", &self.artifact_root)
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dsn: "postgresql://forge_studio@127.0.0.1:5432/forge_game".into(),
            artifact_root: PathBuf::from("/var/lib/forge/studio/artifacts"),
        }
    }
}

impl Config {
    pub fn new(dsn: impl Into<String>, artifact_root: impl Into<PathBuf>) -> Self {
        Self {
            dsn: dsn.into(),
            artifact_root: artifact_root.into(),
        }
    }

    pub fn validate(&self) -> Result<(), BootError> {
        if self.dsn.trim().is_empty() {
            return Err(BootError::Configuration("dsn must not be empty".into()));
        }
        if !self.artifact_root.is_absolute()
            || self.artifact_root.as_os_str().is_empty()
            || self
                .artifact_root
                .components()
                .any(|c| c == Component::ParentDir)
        {
            return Err(BootError::Configuration(
                "artifact_root must be an absolute path without parent segments".into(),
            ));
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
            Self::Configuration(msg) => write!(f, "studio configuration error: {msg}"),
            Self::Registration(err) => write!(f, "studio registration error: {err}"),
            Self::Construction(msg) => write!(f, "studio construction error: {msg}"),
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
