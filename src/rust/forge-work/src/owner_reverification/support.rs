use serde_json::Value;
use uuid::Uuid;

use crate::work_error::WorkError;

use super::contract::SOURCE;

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

pub(super) fn is_canonical_uuid(value: &Value) -> bool {
    value
        .as_str()
        .map(|raw| {
            Uuid::parse_str(raw)
                .map(|parsed| parsed.to_string() == raw)
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

pub(super) fn source_identity_of(review: &Value) -> Vec<Value> {
    SOURCE.iter().map(|key| review[*key].clone()).collect()
}
