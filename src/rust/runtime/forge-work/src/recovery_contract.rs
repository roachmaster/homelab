//! Pure bindings for a server-issued native feedback-delivery
//! continuation (work_context_recovery_contract.py): builds and
//! validates the FORGE_FEEDBACK_RECOVERY_V1: resume note that
//! authenticates a feedback recovery resume.
//!
//! The Python validator calls work_policy.native_policy_matches;
//! that policy table lives in forge_work::worker, so the predicate
//! is injected here - the caller supplies it.

use serde_json::{json, Map, Value};

use crate::canonical::canonical_json;
use crate::validation::{is_canonical_uuid, is_commit, is_digest};

pub const RECOVERY_POLICY: &str = "forge-native-feedback-recovery-v1";
pub const RECOVERY_PREFIX: &str = "FORGE_FEEDBACK_RECOVERY_V1:";
pub const RECOVERY_SUMMARY: &str = "Trusted build feedback is temporarily unavailable.";
pub const LEGACY_SUMMARY: &str = "The current review feedback could not be verified.";

const UUID_FIELDS: [&str; 6] = [
    "workflow_id",
    "task_id",
    "stopped_attempt_id",
    "feedback_id",
    "feedback_parent_attempt_id",
    "reconciliation_receipt_id",
];
const DIGEST_FIELDS: [&str; 2] = ["feedback_sha256", "workspace_digest"];

fn validate(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .filter(|object| {
            object.len() == UUID_FIELDS.len() + DIGEST_FIELDS.len() + 2
                && UUID_FIELDS.iter().all(|key| object.contains_key(*key))
                && DIGEST_FIELDS.iter().all(|key| object.contains_key(*key))
                && object.contains_key("policy")
                && object.contains_key("base_revision")
        })
        .ok_or_else(|| "Invalid feedback recovery identity".to_string())?;
    if object["policy"].as_str() != Some(RECOVERY_POLICY) {
        return Err("Invalid feedback recovery identity".to_string());
    }
    for key in UUID_FIELDS {
        if !is_canonical_uuid(&object[key]) {
            return Err("Invalid feedback recovery UUID".to_string());
        }
    }
    for key in DIGEST_FIELDS {
        if !is_digest(&object[key]) {
            return Err("Invalid feedback recovery digest".to_string());
        }
    }
    if !is_commit(&object["base_revision"]) {
        return Err("Invalid feedback recovery source".to_string());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn make_recovery_note(
    workflow_id: &str,
    task_id: &str,
    stopped_attempt_id: &str,
    feedback_id: &str,
    feedback_sha256: &str,
    feedback_parent_attempt_id: &str,
    workspace_digest: &str,
    reconciliation_receipt_id: &str,
    base_revision: &str,
) -> Result<String, String> {
    let value = json!({
        "policy": RECOVERY_POLICY,
        "workflow_id": workflow_id,
        "task_id": task_id,
        "stopped_attempt_id": stopped_attempt_id,
        "feedback_id": feedback_id,
        "feedback_sha256": feedback_sha256,
        "feedback_parent_attempt_id": feedback_parent_attempt_id,
        "workspace_digest": workspace_digest,
        "reconciliation_receipt_id": reconciliation_receipt_id,
        "base_revision": base_revision,
    });
    validate(&value)?;
    let note = format!("{RECOVERY_PREFIX}{}", canonical_json(&value));
    if note.len() > 2048 {
        return Err("Oversized feedback recovery identity".to_string());
    }
    Ok(note)
}

/// Accept only authenticated native resume metadata, never a model
/// artifact. The caller must already have authenticated the worker
/// feedback envelope, verified its exact immutable bytes/hash and
/// compared the actual workspace. Returns false on any mismatch or
/// malformed input, exactly like the Python (which swallows every
/// exception into False).
pub fn validate_recovery_note(
    note: &str,
    lease: &Value,
    feedback: &Value,
    native_policy_matches: &crate::workflow_policy::NativePolicyMatcher<'_>,
) -> bool {
    validate_inner(note, lease, feedback, native_policy_matches).unwrap_or(false)
}

fn validate_inner(
    note: &str,
    lease: &Value,
    feedback: &Value,
    native_policy_matches: &crate::workflow_policy::NativePolicyMatcher<'_>,
) -> Option<bool> {
    let lease = lease.as_object()?;
    let feedback = feedback.as_object()?;
    if !note.starts_with(RECOVERY_PREFIX)
        || note.len() > 2048
        || lease.get("mode").and_then(Value::as_str) != Some("implement")
        || lease
            .get("workflow_id")
            .map(|v| v.is_null())
            .unwrap_or(true)
        || !lease
            .get("workflow_review_id")
            .map(|v| v.is_null())
            .unwrap_or(true)
        || feedback
            .get("workspace_digest_kind")
            .and_then(Value::as_str)
            != Some("native_receipt")
    {
        return Some(false);
    }
    let recipe = lease.get("recipe").and_then(Value::as_object);
    let plan = lease
        .get("plan_decision_id")
        .filter(|v| !v.is_null())
        .or_else(|| lease.get("scope_plan_decision_id").filter(|v| !v.is_null()));
    let recipe_ok = recipe
        .map(|recipe| {
            crate::validation::is_int(&recipe["version"]) && recipe["version"].as_i64() == Some(2)
        })
        .unwrap_or(false);
    if !recipe_ok {
        return Some(false);
    }
    let recipe = recipe?;
    if !native_policy_matches(
        recipe.get("resource_profile").and_then(Value::as_str),
        recipe.get("backend").and_then(Value::as_str),
        recipe.get("policy_digest").and_then(Value::as_str),
    ) || plan.is_none()
        || feedback.get("plan_decision_id") != plan
    {
        return Some(false);
    }
    let parsed: Value = serde_json::from_str(&note[RECOVERY_PREFIX.len()..]).ok()?;
    validate(&parsed).ok()?;
    if note != format!("{RECOVERY_PREFIX}{}", canonical_json(&parsed)) {
        return Some(false);
    }
    let object = parsed.as_object()?;
    let expected: Map<String, Value> = [
        ("workflow_id", lease.get("workflow_id")),
        ("task_id", lease.get("task_id")),
        ("stopped_attempt_id", lease.get("resume_attempt_id")),
        ("feedback_id", lease.get("feedback_id")),
        ("feedback_sha256", lease.get("feedback_sha256")),
        (
            "feedback_parent_attempt_id",
            feedback.get("parent_attempt_id"),
        ),
        ("workspace_digest", lease.get("resume_workspace_digest")),
        ("base_revision", lease.get("base_revision")),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.cloned().unwrap_or(Value::Null)))
    .collect();
    let bound = expected
        .iter()
        .all(|(key, value)| object.get(key) == Some(value));
    Some(
        bound
            && object.get("feedback_id") == feedback.get("feedback_id")
            && object.get("task_id") == feedback.get("task_id")
            && object.get("workspace_digest") == feedback.get("workspace_digest"),
    )
}

#[cfg(test)]
#[path = "recovery_contract_test.rs"]
mod tests;
