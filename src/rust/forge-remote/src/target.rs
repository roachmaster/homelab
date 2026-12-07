//! Logical node identity and the token bounds remote addressing shares.

use crate::error::RemoteError;

pub const MAX_TOKEN_BYTES: usize = 128;

/// Configured logical node and host incarnation, distinct from operation routing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    node: String,
    incarnation: String,
}
impl Target {
    pub fn new(
        node: impl Into<String>,
        incarnation: impl Into<String>,
    ) -> Result<Self, RemoteError> {
        let value = Self {
            node: node.into(),
            incarnation: incarnation.into(),
        };
        if !valid_token(&value.node) || !valid_token(&value.incarnation) {
            return Err(RemoteError::InvalidRequest);
        }
        Ok(value)
    }
    pub fn node(&self) -> &str {
        &self.node
    }
    pub fn incarnation(&self) -> &str {
        &self.incarnation
    }
}

pub fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests;
