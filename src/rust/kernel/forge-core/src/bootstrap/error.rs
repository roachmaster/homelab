//! Registration and freeze-validation errors for typed factory groups.

use std::{error::Error, fmt};

/// Controlled metadata rejection, independent of application construction errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationError {
    InvalidIdentifier(&'static str),
    EmptyGroup,
    DuplicateProvided(String),
    DuplicateRequirement(String),
    DuplicateGroup(String),
    BindingConflict { binding: String, owner: String },
}

impl fmt::Display for RegistrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIdentifier(field) => write!(f, "invalid {field} identifier"),
            Self::EmptyGroup => write!(f, "a factory group must provide at least one binding"),
            Self::DuplicateProvided(id) => write!(f, "duplicate provided binding {id}"),
            Self::DuplicateRequirement(id) => write!(f, "duplicate requirement {id}"),
            Self::DuplicateGroup(id) => write!(f, "factory group {id} is already registered"),
            Self::BindingConflict { binding, owner } => {
                write!(f, "binding {binding} already belongs to group {owner}")
            }
        }
    }
}

impl Error for RegistrationError {}

/// Validation checks the order the application declares; it does not reorder it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationError {
    MissingRequirement {
        group: String,
        binding: String,
    },
    SelfDependency {
        group: String,
        binding: String,
    },
    DependencyOrder {
        group: String,
        binding: String,
        provider: String,
    },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingRequirement { group, binding } => {
                write!(f, "group {group} requires missing binding {binding}")
            }
            Self::SelfDependency { group, binding } => {
                write!(
                    f,
                    "group {group} declares its own binding {binding} as an external dependency"
                )
            }
            Self::DependencyOrder {
                group,
                binding,
                provider,
            } => {
                write!(
                    f,
                    "group {provider} providing {binding} must precede group {group}"
                )
            }
        }
    }
}

impl Error for ValidationError {}
