//! Failure types for local dispatch, command execution, and bootstrap.
#[cfg(feature = "disk")]
use forge_clients::disk::{ConfigError as DiskConfigError, DiskError};
use forge_clients::node::{NodeConfigError, NodeError};
use forge_core::bootstrap::{RegistrationError, ValidationError};
use forge_core::bridge::{DispatchError, DuplicateRoute};
use forge_core::command::DescriptorError;
use forge_core::ingress::HeaderError;
use std::{error::Error, fmt};

#[derive(Debug)]
pub enum RunError {
    Node(NodeError),
    #[cfg(feature = "jenkins")]
    Jenkins(forge_ci_common::Error),
    #[cfg(feature = "jobs")]
    Jobs(crate::jobs::JobError),
    #[cfg(feature = "disk")]
    Disk(DiskError),
    UnexpectedCommand,
    UnexpectedResponse,
}
impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node(e) => e.fmt(f),
            #[cfg(feature = "jenkins")]
            Self::Jenkins(e) => e.fmt(f),
            #[cfg(feature = "jobs")]
            Self::Jobs(e) => e.fmt(f),
            #[cfg(feature = "disk")]
            Self::Disk(e) => e.fmt(f),
            Self::UnexpectedCommand => f.write_str("unexpected command at admitted binding"),
            Self::UnexpectedResponse => {
                f.write_str("client returned an unexpected response variant")
            }
        }
    }
}
impl Error for RunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Node(e) => Some(e),
            #[cfg(feature = "jenkins")]
            Self::Jenkins(e) => Some(e),
            #[cfg(feature = "jobs")]
            Self::Jobs(e) => Some(e),
            #[cfg(feature = "disk")]
            Self::Disk(e) => Some(e),
            _ => None,
        }
    }
}
#[derive(Debug)]
pub enum AppError {
    Header(HeaderError),
    Dispatch(DispatchError<RunError>),
    RequestIdsExhausted,
}
impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header(e) => e.fmt(f),
            Self::Dispatch(e) => e.fmt(f),
            Self::RequestIdsExhausted => f.write_str("local request identifier space exhausted"),
        }
    }
}
impl Error for AppError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Header(e) => Some(e),
            Self::Dispatch(e) => Some(e),
            _ => None,
        }
    }
}
#[derive(Debug)]
pub enum BootstrapError {
    NodeConfig(NodeConfigError),
    NodeFactory(NodeError),
    #[cfg(feature = "jobs")]
    Jobs(crate::jobs::JobsConfigError),
    #[cfg(feature = "disk")]
    DiskConfig(DiskConfigError),
    #[cfg(feature = "disk")]
    DiskFactory(DiskError),
    Registration(RegistrationError),
    Validation(ValidationError),
    Routes(DuplicateRoute),
    Descriptor(DescriptorError),
    MissingDescriptor(&'static str),
    Header(HeaderError),
}
impl BootstrapError {
    /// Invalid user startup values are usage errors; creation/assembly failures are runtime errors.
    pub fn is_configuration(&self) -> bool {
        match self {
            Self::NodeConfig(_) => true,
            #[cfg(feature = "jobs")]
            Self::Jobs(_) => true,
            #[cfg(feature = "disk")]
            Self::DiskConfig(_) => true,
            _ => false,
        }
    }
}
impl fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NodeConfig(e) => e.fmt(f),
            Self::NodeFactory(e) => e.fmt(f),
            #[cfg(feature = "jobs")]
            Self::Jobs(e) => e.fmt(f),
            #[cfg(feature = "disk")]
            Self::DiskConfig(e) => e.fmt(f),
            #[cfg(feature = "disk")]
            Self::DiskFactory(e) => e.fmt(f),
            Self::Registration(e) => e.fmt(f),
            Self::Validation(e) => e.fmt(f),
            Self::Routes(e) => e.fmt(f),
            Self::Descriptor(e) => e.fmt(f),
            Self::MissingDescriptor(name) => write!(f, "missing command descriptor: {name}"),
            Self::Header(e) => e.fmt(f),
        }
    }
}
impl Error for BootstrapError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::NodeConfig(e) => e,
            Self::NodeFactory(e) => e,
            #[cfg(feature = "jobs")]
            Self::Jobs(e) => e,
            #[cfg(feature = "disk")]
            Self::DiskConfig(e) => e,
            #[cfg(feature = "disk")]
            Self::DiskFactory(e) => e,
            Self::Registration(e) => e,
            Self::Validation(e) => e,
            Self::Routes(e) => e,
            Self::Descriptor(e) => e,
            Self::MissingDescriptor(_) => return None,
            Self::Header(e) => e,
        })
    }
}
