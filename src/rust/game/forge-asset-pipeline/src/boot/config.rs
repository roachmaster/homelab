//! Pure startup configuration and typed boot errors for `forge-asset-pipeline`.

use super::assembly::AssetCookConfig;
use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

/// Pure startup configuration for `forge-asset-pipeline`.
pub type Config = AssetCookConfig;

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
            Self::Configuration(msg) => write!(f, "asset-cook configuration error: {msg}"),
            Self::Registration(err) => write!(f, "asset-cook registration error: {err}"),
            Self::Construction(msg) => write!(f, "asset-cook construction error: {msg}"),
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
