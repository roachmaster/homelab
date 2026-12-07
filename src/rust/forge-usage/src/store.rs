//! Read-only provider usage snapshots, job token rollups, and the
//! coalesced refresh outbox (usage_store.py).
//!
//! The SQL lives behind `UsageStorePort` (PgUsageStore in
//! forge-postgres); the validation, overview assembly and refresh
//! coalescing contract live here.

mod model;
mod service;
mod snapshot;
mod validation;

pub use model::{
    RejectedError, StoreResult, UsageStoreError, MAX_PROFILES, USAGE_ADVISORY_LOCK_SALT,
    USAGE_REFRESH_COALESCE_SECONDS, USAGE_REFRESH_NOTIFY_CHANNEL, USAGE_SNAPSHOT_STALE_SECONDS,
    WORKER_FRESHNESS_SECONDS,
};
pub use validation::{
    is_valid_utc_rfc3339, validate_bounded_text, validate_decimal_counter,
    validate_safe_error_code, validate_utc_rfc3339,
};
pub use snapshot::{validate_attempt_usage, validate_provider_snapshot};
pub use service::format_timestamp;
pub use model::{
    ActiveRow, AttemptRow, OverviewData, ReadinessRow, RefreshOutcome, SnapshotRow, UsageConfig,
    UsageProfileInfo, UsageReadStore, UsageStorePort,
};
pub use service::UsageStore;

#[cfg(test)]
#[path = "store_test.rs"]
mod tests;
