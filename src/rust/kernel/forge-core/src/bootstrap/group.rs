//! Validated factory-group metadata and staged recipe containers.

use super::error::RegistrationError;
use std::fmt;

/// Immutable diagnostics supplied with the same typed group as its recipes.
///
/// Binding identifiers are assembly metadata, not ingress destinations or type
/// lookup keys. Requirements name bindings from *earlier groups*; dependencies
/// between factories inside one cohesive group remain that group's typed recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    id: String,
    provides: Vec<String>,
    requires: Vec<String>,
}

impl GroupInfo {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn provides(&self) -> &[String] {
        &self.provides
    }
    pub fn requires(&self) -> &[String] {
        &self.requires
    }
}

fn valid_identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn identifiers(
    values: &[&str],
    field: &'static str,
    provided: bool,
) -> Result<Vec<String>, RegistrationError> {
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        if !valid_identifier(value) {
            return Err(RegistrationError::InvalidIdentifier(field));
        }
        if result.iter().any(|old| old == value) {
            return Err(if provided {
                RegistrationError::DuplicateProvided((*value).into())
            } else {
                RegistrationError::DuplicateRequirement((*value).into())
            });
        }
        result.push((*value).into());
    }
    Ok(result)
}

/// One complete cohesive set of configured factories/recipes. No factory call
/// occurs here. The registry imposes no erased factory or provider interface.
///
/// Values are deliberately inaccessible through this wrapper before freeze.
/// A caller can still retain its own handle/clone before staging: this API is a
/// construction protocol for trusted code, not a security or effect sandbox.
pub struct PreparedGroup<F> {
    info: GroupInfo,
    factories: F,
}

impl<F> PreparedGroup<F> {
    pub fn new(
        id: impl Into<String>,
        provides: &[&str],
        requires: &[&str],
        factories: F,
    ) -> Result<Self, RegistrationError> {
        let id = id.into();
        if !valid_identifier(&id) {
            return Err(RegistrationError::InvalidIdentifier("group"));
        }
        if provides.is_empty() {
            return Err(RegistrationError::EmptyGroup);
        }
        Ok(Self {
            info: GroupInfo {
                id,
                provides: identifiers(provides, "provided binding", true)?,
                requires: identifiers(requires, "required binding", false)?,
            },
            factories,
        })
    }

    pub fn info(&self) -> &GroupInfo {
        &self.info
    }

    pub(super) fn into_parts(self) -> (GroupInfo, F) {
        (self.info, self.factories)
    }
}

impl<F> fmt::Debug for PreparedGroup<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedGroup")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}
