//! Typed failure modes for `forge-k8s` validation, admission, CLI execution, and verification.

use forge_clients::fs::FsError;
use forge_clients::process::ProcessError;
use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

/// Typed error returned by `forge-k8s` configuration, admission, ports, and tasks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum K8sError {
    Config(String),
    Registration(RegistrationError),
    Validation(String),
    Admission(String),
    CommandFailed {
        command: String,
        exit_code: i32,
        stderr: String,
    },
    Process(String),
    /// Migrate's transaction committed, then a later verify phase stopped
    /// before it could pass or fail. Distinct from drift, which stays
    /// [`Self::CommandFailed`].
    SchemaVerifyIncomplete {
        committed_version: u32,
        phase: String,
        detail: String,
    },
    Io(String),
    Parse(String),
    NotReady(String),
    ContractViolation(Vec<String>),
    HttpProbe(String),
    CleanupFailed(String),
}

impl fmt::Display for K8sError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(msg) => write!(f, "k8s configuration error: {msg}"),
            Self::Registration(err) => write!(f, "k8s registration error: {err}"),
            Self::Validation(msg) => write!(f, "k8s validation error: {msg}"),
            Self::Admission(msg) => write!(f, "k8s admission denied: {msg}"),
            Self::CommandFailed {
                command,
                exit_code,
                stderr,
            } => write!(
                f,
                "command `{command}` failed (exit {exit_code}): {}",
                stderr.trim()
            ),
            Self::Process(msg) => write!(f, "k8s process execution error: {msg}"),
            Self::SchemaVerifyIncomplete {
                committed_version,
                phase,
                detail,
            } => write!(
                f,
                "schema apply committed version {committed_version}; verify phase {phase} did not finish: {detail}; the migration is durable; re-run apply to finish verification"
            ),
            Self::Io(msg) => write!(f, "k8s filesystem error: {msg}"),
            Self::Parse(msg) => write!(f, "k8s output parse error: {msg}"),
            Self::NotReady(msg) => write!(f, "k8s resource not ready: {msg}"),
            Self::ContractViolation(items) => {
                write!(f, "helm contract violation: {}", items.join("; "))
            }
            Self::HttpProbe(msg) => write!(f, "http probe failed: {msg}"),
            Self::CleanupFailed(msg) => write!(f, "smoke cleanup failed: {msg}"),
        }
    }
}

/// Process exit for [`K8sError::SchemaVerifyIncomplete`].
/// Migrate failure and verify drift stay on exit 1.
pub const SCHEMA_VERIFY_INCOMPLETE_EXIT: u8 = 2;

impl K8sError {
    /// CLI status for this failure. Incomplete verify exits 2. Every other
    /// failure exits 1.
    pub fn cli_exit_code(&self) -> u8 {
        match self {
            Self::SchemaVerifyIncomplete { .. } => SCHEMA_VERIFY_INCOMPLETE_EXIT,
            _ => 1,
        }
    }
}

impl Error for K8sError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            _ => None,
        }
    }
}

impl From<ProcessError> for K8sError {
    fn from(value: ProcessError) -> Self {
        Self::Process(value.to_string())
    }
}

impl From<FsError> for K8sError {
    fn from(value: FsError) -> Self {
        Self::Io(value.to_string())
    }
}
