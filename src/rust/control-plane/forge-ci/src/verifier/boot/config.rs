//! Pure startup configuration and typed boot failure for `forge_ci::verifier`.
//!
//! Validation stays free of disk and process effects. Registration and
//! construction failures stay distinct so a bad config never looks like a
//! factory or filesystem error.

use crate::verifier::Config as VerifierConfig;
use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

/// Pure startup configuration for `forge_ci::verifier`.
#[derive(Clone, Debug)]
pub struct Config {
    pub verifier: VerifierConfig,
}

impl Config {
    pub fn new(verifier: VerifierConfig) -> Self {
        Self { verifier }
    }

    /// Pure configuration validation without touching disk or spawning processes.
    pub fn validate(&self) -> Result<(), BootError> {
        self.verifier.validate().map_err(BootError::Configuration)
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
            Self::Configuration(msg) => write!(f, "ci-verifier configuration error: {msg}"),
            Self::Registration(err) => write!(f, "ci-verifier registration error: {err}"),
            Self::Construction(msg) => write!(f, "ci-verifier construction error: {msg}"),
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
