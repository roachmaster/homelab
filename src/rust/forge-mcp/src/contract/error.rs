//! Typed error taxonomy for Mission Control MCP requests.

/// Why a request failed. Dispatch rejections stay distinguishable
/// (stale base vs stale digest vs revoked grant) — see the
/// dispatch-digest-diagnosis defect in the resubmission queue; an MCP
/// error that collapses them would repeat the defect at a new layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McError {
    StaleBase { expected: String, got: String },
    StaleDigest,
    GrantRevoked { profile: String },
    NotFound { what: String },
    InvalidArgs { detail: String },
    Unavailable { detail: String },
}

impl McError {
    /// Stable machine-readable code for MCP error data.
    pub fn code(&self) -> &'static str {
        match self {
            McError::StaleBase { .. } => "stale_base",
            McError::StaleDigest => "stale_digest",
            McError::GrantRevoked { .. } => "grant_revoked",
            McError::NotFound { .. } => "not_found",
            McError::InvalidArgs { .. } => "invalid_args",
            McError::Unavailable { .. } => "unavailable",
        }
    }

    pub fn message(&self) -> String {
        match self {
            McError::StaleBase { expected, got } => {
                format!("stale base: expected {expected}, got {got}")
            }
            McError::StaleDigest => "stale workflow policy digest".into(),
            McError::GrantRevoked { profile } => {
                format!("grant revoked or missing for profile {profile}")
            }
            McError::NotFound { what } => format!("not found: {what}"),
            McError::InvalidArgs { detail } => format!("invalid arguments: {detail}"),
            McError::Unavailable { detail } => format!("unavailable: {detail}"),
        }
    }
}

impl std::fmt::Display for McError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message(), self.code())
    }
}

impl std::error::Error for McError {}
