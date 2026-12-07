use std::{error::Error, fmt};

/// Failures never return a partial document. Library-generated structural
/// diagnostics identify authored locations rather than input values. Trusted
/// custom callbacks choose their own error details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateError {
    Configuration(&'static str),
    Syntax { offset: usize, reason: &'static str },
    Schema { path: String, reason: &'static str },
    UnknownPath(String),
    CompositeInterpolation(String),
    Limit(&'static str),
    Method { name: String, reason: String },
}
impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(reason) => write!(f, "template configuration: {reason}"),
            Self::Syntax { offset, reason } => write!(f, "template byte {offset}: {reason}"),
            Self::Schema { path, reason } => write!(f, "template schema at {path}: {reason}"),
            Self::UnknownPath(path) => write!(f, "undeclared template path: {path}"),
            Self::CompositeInterpolation(path) => {
                write!(f, "use a section for composite template path: {path}")
            }
            Self::Method { name, reason } => write!(f, "template method {name}: {reason}"),
            Self::Limit(name) => write!(f, "template {name} limit exceeded"),
        }
    }
}
impl Error for TemplateError {}
