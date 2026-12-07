use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::ci_contract::SCOPED_PROFILE;

pub const REQUEST_KEYS: [&str; 12] = [
    "action_id",
    "prepare_action_id",
    "workflow_id",
    "project_alias",
    "candidate_commit",
    "candidate_tree",
    "integration_base",
    "gate_manifest_sha256",
    "branch_scope",
    "source_branch",
    "verification_profile",
    "correlation_id",
];

pub(super) fn is_hex40(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn is_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// forge-sdlc-jenkins-v[1-3]:(main|detached|branch/<slug>)
/// fullmatch, hand-rolled from the Python regex.
pub(super) fn is_gate_contract(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("forge-sdlc-jenkins-v") else {
        return false;
    };
    let Some((version, scope)) = rest.split_once(':') else {
        return false;
    };
    if !matches!(version, "1" | "2" | "3" | "4") {
        return false;
    }
    if matches!(scope, "main" | "detached") {
        return true;
    }
    let Some(slug) = scope.strip_prefix("branch/") else {
        return false;
    };
    let bytes = slug.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    // [a-z0-9](?:[a-z0-9._-]{0,56}[a-z0-9])?
    if bytes.len() == 1 {
        return true;
    }
    if bytes.len() > 58 {
        return false;
    }
    let last = bytes[bytes.len() - 1];
    if !last.is_ascii_lowercase() && !last.is_ascii_digit() {
        return false;
    }
    bytes[1..bytes.len() - 1].iter().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
    })
}

pub(super) fn canonical_uuid(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let parsed = Uuid::parse_str(text).ok()?;
    (parsed.to_string() == text).then(|| text.to_string())
}

/// The first provider action remains the logical event ID. A retry has a
/// separately persisted provider action without changing the merge identity.
pub fn verification_action_id(job: &Value) -> Result<Uuid, String> {
    let event = canonical_uuid(&job["post_merge_id"])
        .and_then(|id| Uuid::parse_str(&id).ok())
        .ok_or_else(|| "Invalid post-merge event ID".to_string())?;
    if job["verification_attempt_id"].is_null() {
        return Ok(event);
    }
    canonical_uuid(&job["verification_attempt_id"])
        .and_then(|id| Uuid::parse_str(&id).ok())
        .filter(|attempt| *attempt != event)
        .ok_or_else(|| "Invalid post-merge attempt ID".to_string())
}

pub(super) fn retry_available(job: &Value) -> bool {
    job["retry_unusable_evidence"] == Value::Bool(true)
        && job["verification_attempt_id"].is_null()
        && job["deadline_expired"] != Value::Bool(true)
        && job["cancel_requested"] != Value::Bool(true)
}

pub fn validate_request(job: &Value, request: &Value) -> Result<(), String> {
    let object = request
        .as_object()
        .ok_or_else(|| "Invalid post-merge request shape".to_string())?;
    let keys: std::collections::BTreeSet<&str> = object.keys().map(|key| key.as_str()).collect();
    if keys != REQUEST_KEYS.into_iter().collect() {
        return Err("Invalid post-merge request shape".to_string());
    }
    let profile = request["verification_profile"].as_str().unwrap_or_default();
    if profile != SCOPED_PROFILE && !crate::publication::ci_phases::is_event_profile(profile) {
        return Err("Unsupported post-merge verification profile".to_string());
    }
    let action_id = verification_action_id(job)?;
    let prepare_id = Uuid::new_v5(&action_id, b"prepare-v1").to_string();
    let expected = json!({
        "action_id": action_id.to_string(),
        "prepare_action_id": prepare_id,
        "workflow_id": job["workflow_id"],
        "project_alias": job["project_alias"],
        "candidate_commit": job["merge_commit"],
        "candidate_tree": job["merge_tree"],
        "integration_base": job["merge_commit"],
        "branch_scope": "main",
        "source_branch": "main",
        "verification_profile": profile,
        "correlation_id": job["correlation_id"],
    });
    for (key, value) in expected.as_object().unwrap() {
        if request.get(key) != Some(value) {
            return Err("Post-merge request identity changed".to_string());
        }
    }
    let gate = request["gate_manifest_sha256"].as_str().unwrap_or_default();
    if profile == forge_ci_common::native_policy::NATIVE_PROFILE
        && gate != forge_ci_common::native_policy::native_gate_contract("main")?
    {
        return Err("Post-merge verification requires the native main gate".into());
    }
    if !is_hex64(gate) && !is_gate_contract(gate) {
        return Err("Invalid post-merge gate digest".to_string());
    }
    Ok(())
}
