//! Store constants, error types, row/config types and data ports.

use serde_json::Value;
use std::collections::BTreeMap;

pub const USAGE_ADVISORY_LOCK_SALT: i64 = 2026111902;
pub const USAGE_REFRESH_NOTIFY_CHANNEL: &str = "forge_coding_usage_refresh";
pub const USAGE_SNAPSHOT_STALE_SECONDS: i64 = 900;
pub const USAGE_REFRESH_COALESCE_SECONDS: i64 = 15;
pub const WORKER_FRESHNESS_SECONDS: i64 = 90;
pub const MAX_PROFILES: usize = 64;

/// A queue_store.Rejected equivalent local to this crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedError {
    pub status: u16,
    pub code: String,
}

impl RejectedError {
    pub fn new(status: u16, code: &str) -> RejectedError {
        RejectedError {
            status,
            code: code.to_string(),
        }
    }
}

impl std::fmt::Display for RejectedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.status, self.code)
    }
}

impl std::error::Error for RejectedError {}

#[derive(Debug)]
pub enum UsageStoreError {
    Rejected(RejectedError),
    /// A Python ValueError from the validators or the wide-counter
    /// bound.
    Value(String),
    /// A database failure behind the port (the Python psycopg2 error
    /// propagating out of the store).
    Unavailable(String),
}

impl From<RejectedError> for UsageStoreError {
    fn from(error: RejectedError) -> Self {
        UsageStoreError::Rejected(error)
    }
}

pub type StoreResult<T> = Result<T, UsageStoreError>;

#[derive(Debug, Clone, PartialEq)]
pub struct UsageProfileInfo {
    pub label: String,
    pub backend: String,
    pub model: String,
}

/// The WorkConfig shape the usage store needs, adapted at composition.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageConfig {
    pub owner: String,
    pub allowed_projects: Vec<String>,
    pub profiles: BTreeMap<String, UsageProfileInfo>,
}

#[derive(Debug, Clone)]
pub struct SnapshotRow {
    pub profile_alias: String,
    pub snapshot_state: String,
    pub observed_at: Option<f64>,
    pub source: String,
    pub version: String,
    pub last_error: Option<String>,
    pub allowance: Value,
    pub account_activity: Value,
}

#[derive(Debug, Clone)]
pub struct ReadinessRow {
    pub profiles: Value,
    pub is_fresh: bool,
}

#[derive(Debug, Clone)]
pub struct ActiveRow {
    pub project_alias: String,
    pub task_id: String,
    pub agent_profile: String,
}

#[derive(Debug, Clone)]
pub struct AttemptRow {
    pub agent_profile: String,
    pub usage_json: Option<Value>,
    pub started_at: Option<f64>,
    pub finished_at: Option<f64>,
}

#[derive(Debug, Default)]
pub struct OverviewData {
    pub db_now: f64,
    pub snapshots: Vec<SnapshotRow>,
    pub readiness: Vec<ReadinessRow>,
    pub active: Vec<ActiveRow>,
    pub refresh_pending: Vec<String>,
    pub attempts: Vec<AttemptRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshOutcome {
    Coalesced { refresh_id: String },
    Queued { refresh_id: String },
}

/// The data port behind UsageStore (implemented by PgUsageStore).
pub trait UsageStorePort: Send + Sync {
    fn overview_data(
        &self,
        owner: &str,
        profiles: &[String],
        project_alias: &str,
    ) -> StoreResult<OverviewData>;
    fn enqueue_refresh(
        &self,
        owner: &str,
        profiles: &[String],
        project_alias: &str,
        coalesce_seconds: i64,
    ) -> StoreResult<RefreshOutcome>;
}

/// The store surface the API service consumes.
pub trait UsageReadStore: Send + Sync {
    fn overview(&self, project_alias: &str, profiles: Option<&[String]>) -> StoreResult<Value>;
    fn request_refresh(
        &self,
        project_alias: &str,
        agent_profile: Option<&str>,
    ) -> StoreResult<Value>;
}
