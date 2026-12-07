use crate::io_client::FsError;
use std::{error::Error, fmt};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub max_file_bytes: usize,
    pub max_total_bytes: usize,
    pub max_declarations_per_file: usize,
    pub max_syntax_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            max_depth: 32,
            max_file_bytes: 1024 * 1024,
            max_total_bytes: 32 * 1024 * 1024,
            max_declarations_per_file: 20_000,
            max_syntax_depth: 32,
        }
    }
}

impl Limits {
    pub fn validate(&self) -> Result<(), InspectError> {
        if self.max_entries == 0
            || self.max_entries > 100_000
            || self.max_depth == 0
            || self.max_depth > 64
            || self.max_file_bytes == 0
            || self.max_file_bytes > 4 * 1024 * 1024
            || self.max_total_bytes == 0
            || self.max_total_bytes > 256 * 1024 * 1024
            || self.max_declarations_per_file == 0
            || self.max_declarations_per_file > 100_000
            || self.max_syntax_depth == 0
            || self.max_syntax_depth > 64
        {
            return Err(InspectError::Configuration(
                "limits must be positive and within documented hard ceilings",
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum InspectError {
    Configuration(&'static str),
    Limit(&'static str),
    Protocol(&'static str),
    Filesystem(FsError),
}

impl fmt::Display for InspectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(s) => write!(f, "configuration: {s}"),
            Self::Limit(s) => write!(f, "inspection limit: {s}"),
            Self::Protocol(s) => write!(f, "filesystem protocol: {s}"),
            Self::Filesystem(e) => e.fmt(f),
        }
    }
}

impl Error for InspectError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Filesystem(e) => Some(e),
            _ => None,
        }
    }
}

/// Inspect the configured root; filesystem authority is not supplied by headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectRequest {
    Project,
}
