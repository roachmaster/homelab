//! Typed startup configuration and errors for `forge-repo-tools::boot`.

use crate::assembly::RepoToolsConfig;
use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

/// Pure startup configuration for `forge-repo-tools`.
pub type Config = RepoToolsConfig;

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
            Self::Configuration(msg) => write!(f, "repo-tools configuration error: {msg}"),
            Self::Registration(err) => write!(f, "repo-tools registration error: {err}"),
            Self::Construction(msg) => write!(f, "repo-tools construction error: {msg}"),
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
