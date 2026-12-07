//! Typed error surface for the opt-in CLI adapter.

use super::io::SourceError;
use std::{error::Error, fmt};

#[derive(Debug)]
pub(super) enum CliError {
    Usage(String),
    Source(SourceError),
    Template(crate::TemplateError),
    Assembly(crate::assembly::AssemblyError),
    Registration(forge_core::bootstrap::RegistrationError),
    Validation(forge_core::bootstrap::ValidationError),
    Header(forge_core::ingress::HeaderError),
    Descriptor(forge_core::command::DescriptorError),
    Duplicate(forge_core::bridge::DuplicateRoute),
    Invariant(&'static str),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(e) => f.write_str(e),
            Self::Source(e) => e.fmt(f),
            Self::Template(e) => e.fmt(f),
            Self::Assembly(e) => e.fmt(f),
            Self::Registration(e) => e.fmt(f),
            Self::Validation(e) => e.fmt(f),
            Self::Header(e) => e.fmt(f),
            Self::Descriptor(e) => e.fmt(f),
            Self::Duplicate(e) => e.fmt(f),
            Self::Invariant(e) => f.write_str(e),
        }
    }
}

impl Error for CliError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Source(e) => Some(e),
            Self::Template(e) => Some(e),
            Self::Assembly(e) => Some(e),
            Self::Registration(e) => Some(e),
            Self::Validation(e) => Some(e),
            Self::Header(e) => Some(e),
            Self::Descriptor(e) => Some(e),
            Self::Duplicate(e) => Some(e),
            _ => None,
        }
    }
}
