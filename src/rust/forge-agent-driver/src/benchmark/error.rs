//! Adapter error for the fixture benchmark client.

use std::convert::Infallible;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeError(pub String);

impl std::fmt::Display for ForgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ForgeError {}

impl From<Infallible> for ForgeError {
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

pub(super) fn forge_error(message: String) -> ForgeError {
    ForgeError(message)
}
