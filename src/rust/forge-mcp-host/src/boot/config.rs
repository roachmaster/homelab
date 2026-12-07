//! Pure startup configuration and typed boot errors for `forge-mcp-host`.

use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

/// Pure startup configuration for `forge-mcp-host`.
#[derive(Clone)]
pub struct Config {
    pub pg_dsn: Option<String>,
    pub dispatch_url: String,
    pub token: Option<String>,
    pub require_mission_control: bool,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("pg_dsn", &self.pg_dsn.as_ref().map(|_| "<redacted>"))
            .field("dispatch_url", &self.dispatch_url)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("require_mission_control", &self.require_mission_control)
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pg_dsn: Some("postgresql://mcp@127.0.0.1:5432/homelab".into()),
            dispatch_url: "http://127.0.0.1:18080/v1/dispatch".into(),
            token: Some("configured-token".into()),
            require_mission_control: true,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), BootError> {
        if !(self.dispatch_url.starts_with("http://") || self.dispatch_url.starts_with("https://"))
        {
            return Err(BootError::Configuration(
                "dispatch_url must start with http:// or https://".into(),
            ));
        }
        if let Some(dsn) = &self.pg_dsn {
            if dsn.trim().is_empty() {
                return Err(BootError::Configuration("pg_dsn must not be empty".into()));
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
            Self::Configuration(msg) => write!(f, "mcp-host configuration error: {msg}"),
            Self::Registration(err) => write!(f, "mcp-host registration error: {err}"),
            Self::Construction(msg) => write!(f, "mcp-host construction error: {msg}"),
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
