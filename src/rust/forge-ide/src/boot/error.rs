use crate::{io_client::FsError, task::InspectError};
use forge_core::bootstrap::RegistrationError;
use std::{error::Error, fmt};

#[derive(Debug)]
pub enum AssemblyError {
    Configuration(InspectError),
    Registration(RegistrationError),
    Filesystem(FsError),
}

impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(e) => e.fmt(f),
            Self::Registration(e) => e.fmt(f),
            Self::Filesystem(e) => e.fmt(f),
        }
    }
}

impl Error for AssemblyError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Configuration(e) => Some(e),
            Self::Registration(e) => Some(e),
            Self::Filesystem(e) => Some(e),
        }
    }
}
