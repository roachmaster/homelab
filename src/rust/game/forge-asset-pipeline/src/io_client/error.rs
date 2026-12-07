//! Typed error surface for `forge-asset-pipeline`.

use std::fmt;

/// Typed errors across recipe/level validation, PNG/SVG processing, and `IoClient` ports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CookError {
    Config(String),
    Recipe(String),
    Level(String),
    Png(String),
    Io(String),
    Process(String),
}

impl fmt::Display for CookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(m) => write!(f, "configuration error: {m}"),
            Self::Recipe(m) | Self::Level(m) | Self::Png(m) => f.write_str(m),
            Self::Io(m) => write!(f, "I/O error: {m}"),
            Self::Process(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for CookError {}
