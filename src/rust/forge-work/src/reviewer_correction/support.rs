use serde_json::Value;
use uuid::Uuid;

use crate::work_error::WorkError;

pub(super) fn not_reviewable() -> WorkError {
    WorkError::rejected(409, "not_reviewable")
}

pub(super) fn reconcile_required() -> WorkError {
    WorkError::rejected(409, "reconcile_required")
}

pub(super) fn mismatch() -> WorkError {
    WorkError::rejected(409, "result_mismatch")
}

pub(super) fn opt_uuid(row: &Value, key: &str) -> Option<Uuid> {
    row[key].as_str().and_then(|raw| raw.parse().ok())
}

pub(super) fn peer_error() -> WorkError {
    WorkError::store("PeerReviewError")
}
