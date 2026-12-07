use serde_json::Value;

pub const PRODUCER_ACTOR: &str = "service:forge-publication-worker";
pub const STAGE_STARTED: &str = "stage_started";
pub const STAGE_COMPLETED: &str = "stage_completed";
pub const BACKOFF_BASE_SECONDS: i64 = 5;
pub const BACKOFF_MULTIPLIER: i64 = 3;
pub const BACKOFF_CAP_SECONDS: i64 = 300;
pub const MAX_INTENT_AGE_SECONDS: f64 = 24.0 * 3600.0;
pub const PROGRESS_MAX_BYTES: u64 = 1024 * 1024;
pub const LIFECYCLE_ORDER: [&str; 4] = ["submitted", "queued", "building", "finished"];
pub const HISTORY_FILE: &str = "lifecycle.jsonl";
pub const EMITTED_FILE: &str = "emitted.json";
pub const INTENTS_FILE: &str = "pending-emissions.json";
pub const RECONCILIATION_FILE: &str = "reconciliation.json";
pub const PROGRESS_STATE_FILE: &str = "progress-state.json";

/// Map a Jenkins result word to a DTO build_result value, or None.
pub fn map_build_result(value: Option<&Value>) -> Option<&'static str> {
    let raw = value?.as_str()?.trim().to_ascii_uppercase();
    match raw.as_str() {
        "SUCCESS" => Some("success"),
        "FAILURE" => Some("failure"),
        "UNSTABLE" => Some("unstable"),
        "ABORTED" => Some("aborted"),
        "NOT_BUILT" => Some("not_built"),
        _ => None,
    }
}

/// Map a verifier returncode to a DTO stage_status value: 0 success,
/// 124 timeout abort, anything else failure.
pub fn map_stage_status(returncode: i64) -> &'static str {
    match returncode {
        0 => "success",
        124 => "aborted",
        _ => "failure",
    }
}

/// Producer delivery id: `<action_id>:<kind>` (plain form; the tracker
/// path above uses the digest form).
pub fn producer_lifecycle_delivery_id(action_id: &str, kind: &str) -> String {
    format!("{action_id}:{kind}")
}

/// Producer stage delivery id: `<action_id>:<kind>:<index>`.
pub fn producer_stage_delivery_id(action_id: &str, kind: &str, index: i64) -> String {
    format!("{action_id}:{kind}:{index}")
}
