use crate::work_error::WorkError;

pub const MAX_REQUEST_BYTES: usize = 32 * 1024;
pub const MAX_PROMPT_BYTES: usize = 8192;
pub const MAX_ACCEPTANCE_BYTES: usize = 2048;
pub const MAX_NOTE_BYTES: usize = 2048;
pub(super) const RESULT_MIN_LIMIT_BYTES: i64 = 4;
pub(super) const RESULT_MAX_LIMIT_BYTES: i64 = 16384;
pub(super) const RESULT_DEFAULT_LIMIT_BYTES: i64 = RESULT_MAX_LIMIT_BYTES;

pub(super) const CONFLICT_CODES: [&str; 7] = [
    "idempotency_conflict",
    "revision_conflict",
    "not_cancellable",
    "reconcile_required",
    "not_reviewable",
    "stale_reconciliation",
    "result_mismatch",
];
pub(super) const SUBMIT_MISMATCH_REASONS: [&str; 6] = [
    "base_stale",
    "policy_stale",
    "policy_missing",
    "policy_not_applicable",
    "workflow_mode",
    "workflow_profile",
];
pub(super) const SUBMIT_DENIED_REASONS: [&str; 4] = [
    "mode_not_granted",
    "profile_not_granted",
    "profile_disabled",
    "profile_mode_not_allowed",
];
/// work_external_policy.MODES: the modes an external profile may
/// be submitted with over the API.
pub(super) const SUBMIT_EXTERNAL_MODES: [&str; 2] = ["plan", "review"];
pub(super) const VALID_STATUS_FILTERS: [&str; 15] = [
    "queued",
    "running",
    "cancel_requested",
    "awaiting_review",
    "completed",
    "cancelled",
    "failed",
    "quota_blocked",
    "blocked_auth",
    "blocked_permission",
    "needs_reconcile",
    "active",
    "attention",
    "history",
    "all",
];

pub type Headers = [(String, String)];

fn header_values<'a>(headers: &'a Headers, name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

pub(super) fn invalid_request() -> WorkError {
    WorkError::rejected(400, "invalid_request")
}

pub(super) fn unavailable() -> WorkError {
    WorkError::rejected(503, "unavailable")
}

// ---------------------------------------------------------------------
// Destinations and extension versions
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkDestination {
    Catalog,
    Submit,
    Get,
    List,
    Events,
    Cancel,
    Result,
    Accept,
    Resume,
    PlanDecide,
    ReviewDecide,
    Repair,
    PublicationRetry,
    CicdStageLog,
}

impl WorkDestination {
    pub fn value(self) -> &'static str {
        match self {
            WorkDestination::Catalog => "ide.work.catalog",
            WorkDestination::Submit => "ide.work.submit",
            WorkDestination::Get => "ide.work.get",
            WorkDestination::List => "ide.work.list",
            WorkDestination::Events => "ide.work.events",
            WorkDestination::Cancel => "ide.work.cancel",
            WorkDestination::Result => "ide.work.result",
            WorkDestination::Accept => "ide.work.accept",
            WorkDestination::Resume => "ide.work.resume",
            WorkDestination::PlanDecide => "ide.work.plan.decide",
            WorkDestination::ReviewDecide => "ide.work.review.decide",
            WorkDestination::Repair => "ide.work.repair",
            WorkDestination::PublicationRetry => "ide.work.publication.retry",
            WorkDestination::CicdStageLog => "ide.work.cicd.stage_log",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "ide.work.catalog" => WorkDestination::Catalog,
            "ide.work.submit" => WorkDestination::Submit,
            "ide.work.get" => WorkDestination::Get,
            "ide.work.list" => WorkDestination::List,
            "ide.work.events" => WorkDestination::Events,
            "ide.work.cancel" => WorkDestination::Cancel,
            "ide.work.result" => WorkDestination::Result,
            "ide.work.accept" => WorkDestination::Accept,
            "ide.work.resume" => WorkDestination::Resume,
            "ide.work.plan.decide" => WorkDestination::PlanDecide,
            "ide.work.review.decide" => WorkDestination::ReviewDecide,
            "ide.work.repair" => WorkDestination::Repair,
            "ide.work.publication.retry" => WorkDestination::PublicationRetry,
            "ide.work.cicd.stage_log" => WorkDestination::CicdStageLog,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtensionVersions {
    pub delivery: Option<i64>,
    pub retry_events: Option<i64>,
    pub event_attribution: Option<i64>,
    pub defect_metadata: Option<i64>,
}

fn extension_version(headers: &Headers, name: &str) -> Result<Option<i64>, WorkError> {
    let values = header_values(headers, name);
    if values.is_empty() {
        return Ok(None);
    }
    if values == ["1"] {
        return Ok(Some(1));
    }
    Err(invalid_request())
}

pub fn delivery_version(headers: &Headers) -> Result<Option<i64>, WorkError> {
    extension_version(headers, "Forge-Delivery-Version")
}

pub fn retry_events_version(headers: &Headers) -> Result<Option<i64>, WorkError> {
    extension_version(headers, "Forge-Retry-Events-Version")
}

pub fn event_attribution_version(headers: &Headers) -> Result<Option<i64>, WorkError> {
    extension_version(headers, "Forge-Event-Attribution-Version")
}

/// True when any Forge-Destination header carries the ide.work.
/// prefix (work_api.handles).
pub fn handles(headers: &Headers) -> bool {
    header_values(headers, "Forge-Destination")
        .iter()
        .any(|value| value.starts_with("ide.work."))
}

const ROUTE_HEADERS: [&str; 4] = [
    "forge-envelope-version",
    "forge-contract-version",
    "forge-destination",
    "forge-request-id",
];
const EXTENSION_HEADERS: [&str; 4] = [
    "forge-delivery-version",
    "forge-retry-events-version",
    "forge-event-attribution-version",
    "forge-defect-metadata-version",
];

/// work_api.destination: validates the extension versions
/// first (a malformed one rejects before any effect), then the
/// shared dispatch-destination rules over the remaining headers.
pub fn destination(headers: &Headers) -> Result<(WorkDestination, ExtensionVersions), WorkError> {
    let versions = ExtensionVersions {
        delivery: delivery_version(headers)?,
        retry_events: retry_events_version(headers)?,
        event_attribution: event_attribution_version(headers)?,
        defect_metadata: extension_version(headers, "Forge-Defect-Metadata-Version")?,
    };
    let route_headers: Vec<(String, String)> = headers
        .iter()
        .filter(|(key, _)| !EXTENSION_HEADERS.contains(&key.to_ascii_lowercase().as_str()))
        .cloned()
        .collect();
    for (key, _) in &route_headers {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("forge-") && !ROUTE_HEADERS.contains(&lower.as_str()) {
            return Err(invalid_request());
        }
    }
    if header_values(&route_headers, "Forge-Envelope-Version") != ["1"]
        || header_values(&route_headers, "Forge-Contract-Version") != ["1"]
    {
        return Err(invalid_request());
    }
    let destinations = header_values(&route_headers, "Forge-Destination");
    if destinations.len() != 1 {
        return Err(invalid_request());
    }
    WorkDestination::parse(destinations[0])
        .map(|route| (route, versions))
        .ok_or_else(|| WorkError::rejected(404, "not_found"))
}

// ---------------------------------------------------------------------
// Envelopes and failure mapping
// ---------------------------------------------------------------------
