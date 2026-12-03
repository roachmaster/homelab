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
