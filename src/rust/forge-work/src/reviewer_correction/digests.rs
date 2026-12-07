use serde_json::{json, Value};

use crate::control_replay::resume_intent;
use crate::execution_policy::sha256_canonical;

/// _resume_intent_digest (work_store): the canonical resume
/// intent document.
pub(crate) fn resume_intent_digest(
    project_alias: &str,
    task_id: &str,
    expected_revision: i64,
    agent_profile: &str,
    reconciliation_receipt_id: &str,
    note: &str,
) -> String {
    legacy_resume_intent_digest(resume_intent(
        project_alias,
        task_id,
        expected_revision,
        agent_profile,
        reconciliation_receipt_id,
        note,
    ))
}

fn legacy_resume_intent_digest(mut intent: Value) -> String {
    intent["action"] = json!("resume");
    sha256_canonical(&intent)
}

pub(super) fn digests_from_resume_request(request: &Value) -> Option<(String, String)> {
    let intent = resume_intent(
        request["project_alias"].as_str()?,
        request["task_id"].as_str()?,
        request["expected_revision"].as_i64()?,
        request["agent_profile"].as_str()?,
        request["reconciliation_receipt_id"].as_str()?,
        request["note"].as_str()?,
    );
    let control_digest = sha256_canonical(&intent);
    Some((legacy_resume_intent_digest(intent), control_digest))
}
