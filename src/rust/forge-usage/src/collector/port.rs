//! The collector's poll store port and monotonic clock.

use serde_json::Value;
use std::sync::Arc;

/// The collector's poll store (the usage surface of
/// work_worker_store.py, ported with this slice).
pub trait UsagePollStore: Send + Sync {
    fn begin_usage_poll(&self, profile_alias: &str) -> Result<Value, String>;
    fn next_refresh(&self) -> Result<Option<Value>, String>;
    fn record_usage(
        &self,
        profile_alias: &str,
        generation: i64,
        configuration_epoch: i64,
        snapshot: &Value,
    ) -> Result<bool, String>;
    fn fail_usage_poll(
        &self,
        profile_alias: &str,
        generation: i64,
        configuration_epoch: i64,
        code: &str,
    ) -> Result<(), String>;
}

/// Monotonic seconds clock for the collector.
pub type CollectorClock = Arc<dyn Fn() -> f64 + Send + Sync>;

pub fn system_monotonic() -> CollectorClock {
    let start = std::time::Instant::now();
    Arc::new(move || start.elapsed().as_secs_f64())
}
