use serde_json::{json, Value};
use uuid::Uuid;

/// The authenticated owner entry's command (the API's resume
/// command, review-task scope): field validation happens
/// inside resume(), in Python's order.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewerCorrectionResume {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub agent_profile: String,
    pub reconciliation_receipt_id: Uuid,
    pub idempotency_key: String,
    pub note: String,
}

pub(super) fn request_doc(command: &ReviewerCorrectionResume) -> Value {
    json!({
        "project_alias": command.project_alias,
        "task_id": command.task_id.to_string(),
        "expected_revision": command.expected_revision,
        "agent_profile": command.agent_profile,
        "reconciliation_receipt_id": command.reconciliation_receipt_id.to_string(),
        "idempotency_key": command.idempotency_key,
        "note": command.note,
    })
}

pub(super) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}
