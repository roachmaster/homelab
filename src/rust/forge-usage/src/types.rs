//! Pure, bounded usage DTO validation and canonical attempt accounting
//! (usage_types.py).
//!
//! Provider/account allowance and Forge-attributed attempt counters are
//! different scopes. This module does not access providers, files,
//! processes or a database.

mod attempt;
mod core;
mod documents;
mod provider_usage;
mod scalar;

pub use attempt::{add_decimal, normalize_attempt_usage, sum_counters};
pub use core::{
    InvalidUsage, UsageResult, MAX_BUCKETS, MAX_COUNTER_DIGITS, MAX_DAILY, MAX_PROVIDERS,
    SAFE_ERRORS,
};
pub use documents::{account_activity, allowance, jobs};
pub use provider_usage::{validate_snapshot, ProviderUsage};
pub use scalar::{
    boolean, counter, enum_str, exact, identifier, int_in_range, is_counter_str, is_name,
    is_uuid36, is_valid_day, is_valid_timestamp, text, timestamp,
};

#[cfg(test)]
#[path = "types_test.rs"]
mod tests;
