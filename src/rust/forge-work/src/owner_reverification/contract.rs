use serde_json::{json, Value};
use uuid::Uuid;

use crate::execution_policy::sha256_canonical;
use crate::owner_control::OWNER_VERIFY_RETRY;

pub const POLICY: &str = "forge-owner-verification-recovery-v2";
pub const V1: &str = OWNER_VERIFY_RETRY;
pub const STATUS: &str = "owner_verification_queued";
pub const CHECKS: [&str; 3] = ["make-ci", "browser-acceptance", "agent-runner-tests"];
/// The source-identity fields, in Python's SOURCE order.
pub const SOURCE: [&str; 10] = [
    "owner_id",
    "project_alias",
    "task_id",
    "attempt_id",
    "plan_decision_id",
    "scope_plan_decision_id",
    "reconciliation_receipt_id",
    "base_revision",
    "workspace_digest",
    "parent_result_sha256",
];

pub fn source_key(workflow_id: Uuid, review_id: Uuid) -> String {
    format!("owner-verification-recovery-v2:{workflow_id}:{review_id}")
}

/// sha256_canonical of the request document without its
/// idempotency key, plus {action: 'review_decide'}.
pub fn request_digest(request: &Value) -> String {
    let mut doc = request.clone();
    if let Some(map) = doc.as_object_mut() {
        map.remove("idempotency_key");
        map.insert("action".to_string(), json!("review_decide"));
    }
    sha256_canonical(&doc)
}

#[cfg(test)]
#[path = "../owner_reverification_test.rs"]
mod tests;
