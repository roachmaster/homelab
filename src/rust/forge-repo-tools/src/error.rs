//! Typed error surface for `forge-repo-tools`.

use std::fmt;

/// Typed errors across architecture guards, YAML/Rust parsing, and `IoClient` ports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoToolError {
    Config(String),
    Io(String),
    Parse(String),
    Process(String),
    Violation(String),
}

impl fmt::Display for RepoToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(m) => write!(f, "configuration error: {m}"),
            Self::Io(m) => write!(f, "I/O error: {m}"),
            Self::Parse(m) => write!(f, "parse error: {m}"),
            Self::Process(m) => write!(f, "process error: {m}"),
            Self::Violation(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for RepoToolError {}
