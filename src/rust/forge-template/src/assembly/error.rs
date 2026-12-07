//! Typed startup configuration and registration error surface.

use crate::TemplateError;
use forge_core::bootstrap::RegistrationError;
use std::{error::Error, fmt};

/// Startup validation/registration failures preserve their typed causes. Syntax,
/// method-expression and context failures occur later at creation/render as
/// documented; successful registration is not proof that a document can render.
#[derive(Debug, PartialEq, Eq)]
pub enum AssemblyError {
    Configuration(TemplateError),
    Registration(RegistrationError),
}
impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(error) => write!(f, "renderer configuration: {error}"),
            Self::Registration(error) => error.fmt(f),
        }
    }
}
impl Error for AssemblyError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Configuration(error) => Some(error),
            Self::Registration(error) => Some(error),
        }
    }
}
