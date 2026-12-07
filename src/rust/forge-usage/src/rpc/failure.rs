//! Sanitized provider failure contract for metadata transports.

use crate::types::SAFE_ERRORS;

/// A provider failure with a sanitized code (ProviderFailure in
/// usage_rpc.py): unknown codes collapse to "unavailable".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderFailure {
    pub code: String,
}

impl ProviderFailure {
    pub fn new(code: &str) -> ProviderFailure {
        let code = if SAFE_ERRORS.contains(&code) {
            code
        } else {
            "unavailable"
        };
        ProviderFailure {
            code: code.to_string(),
        }
    }

    pub fn unavailable() -> ProviderFailure {
        ProviderFailure::new("unavailable")
    }
}

impl std::fmt::Display for ProviderFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code)
    }
}

impl std::error::Error for ProviderFailure {}

pub type ProviderResult<T> = Result<T, ProviderFailure>;
