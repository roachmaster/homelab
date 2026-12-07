//! Usage DTO constants and the sanitized contract failure type.

pub const MAX_PROVIDERS: usize = 64;
pub const MAX_BUCKETS: usize = 16;
pub const MAX_DAILY: usize = 31;
/// 10^40 - 1, the largest canonical counter (40 nines).
pub const MAX_COUNTER_DIGITS: usize = 40;

pub const SAFE_ERRORS: &[&str] = &[
    "auth_required",
    "unavailable",
    "unsupported_version",
    "malformed_metadata",
    "response_limit",
    "timeout",
    "account_changed",
    "unsupported_auth_mode",
    "unsupported_headless",
    "unknown_profile",
    "setup_required",
];

/// A sanitized contract failure; never contains raw provider output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidUsage(pub &'static str);

impl std::fmt::Display for InvalidUsage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for InvalidUsage {}

pub type UsageResult<T> = Result<T, InvalidUsage>;

pub(super) fn invalid<T>(message: &'static str) -> UsageResult<T> {
    Err(InvalidUsage(message))
}
