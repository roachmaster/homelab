//! Typed boot error for `forge-mcp` registration and construction.

use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

/// Typed boot failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "mcp configuration error: {msg}"),
            Self::Registration(err) => write!(f, "mcp registration error: {err}"),
            Self::Construction(msg) => write!(f, "mcp construction error: {msg}"),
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
