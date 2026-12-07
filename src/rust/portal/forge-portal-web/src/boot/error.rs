//! Typed startup and host errors for `forge-ide-web-host`.

use forge_core::bootstrap::RegistrationError;
use std::{error::Error, fmt, io};

#[derive(Debug)]
pub enum HostError {
    Configuration(&'static str),
    Io(io::ErrorKind),
    Assembly,
    Limit,
    InvalidReport,
    Entropy,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(s) => write!(f, "invalid UI host configuration: {s}"),
            Self::Io(k) => write!(f, "UI host I/O failed: {k:?}"),
            Self::Assembly => f.write_str("UI host dependency construction failed"),
            Self::Limit => f.write_str("UI host limit exceeded"),
            Self::InvalidReport => f.write_str("invalid report projection"),
            Self::Entropy => f.write_str("operating-system randomness unavailable"),
        }
    }
}

impl Error for HostError {}

impl From<io::Error> for HostError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.kind())
    }
}

impl From<forge_web_host::http::ServeError> for HostError {
    fn from(e: forge_web_host::http::ServeError) -> Self {
        match e {
            forge_web_host::http::ServeError::Io(kind) => Self::Io(kind),
            forge_web_host::http::ServeError::WorkerPanicked => Self::Assembly,
        }
    }
}

impl From<forge_web_host::session::SessionError> for HostError {
    fn from(e: forge_web_host::session::SessionError) -> Self {
        match e {
            forge_web_host::session::SessionError::Entropy => Self::Entropy,
            forge_web_host::session::SessionError::Configuration(msg) => Self::Configuration(msg),
        }
    }
}

impl From<forge_web_host::assets::AssetError> for HostError {
    fn from(e: forge_web_host::assets::AssetError) -> Self {
        match e {
            forge_web_host::assets::AssetError::Configuration(msg) => Self::Configuration(msg),
            forge_web_host::assets::AssetError::Assembly => Self::Assembly,
        }
    }
}

impl From<forge_web_host::dispatch::DispatchBuildError> for HostError {
    fn from(_: forge_web_host::dispatch::DispatchBuildError) -> Self {
        Self::Assembly
    }
}

#[cfg(feature = "studio-mount")]

impl From<forge_studio::relay::RelayConfigError> for HostError {
    fn from(e: forge_studio::relay::RelayConfigError) -> Self {
        match e {
            forge_studio::relay::RelayConfigError::InvalidPreviewOrigin(msg) => {
                Self::Configuration(msg)
            }
            forge_studio::relay::RelayConfigError::InvalidEndpoint => Self::Configuration(
                "Studio requires a loopback endpoint and an absolute token path",
            ),
            forge_studio::relay::RelayConfigError::TokenFileNotPrivate => {
                Self::Configuration("chat token file must be private")
            }
            forge_studio::relay::RelayConfigError::InvalidTokenFile => {
                Self::Configuration("invalid chat token file")
            }
        }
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
            Self::Configuration(msg) => write!(f, "ide-web-host configuration error: {msg}"),
            Self::Registration(err) => write!(f, "ide-web-host registration error: {err}"),
            Self::Construction(msg) => write!(f, "ide-web-host construction error: {msg}"),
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
