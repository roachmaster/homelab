use serde_json::{json, Value};

use crate::owner_control::{is_hex, is_int, key_set, verification_failure};
use crate::work_error::WorkError;
use crate::workflow::{text, uuid_of};

use super::contract::CHECKS;
use super::support::{is_canonical_uuid, not_reviewable};

/// failed_ci: the review's delivery failure document, proven
/// either by the original ancestry-preflight contract
/// (verification_failure) or by the witnessed CI-failure
/// shape: same failure document, but the checks ran at the
/// candidate commit and at least one failed, witnessed by a
/// verification_failed finding.
pub fn failed_ci(q: &Value) -> Result<Value, WorkError> {
    if !q["verification"].is_object()
        || !q["finish_receipt"].is_object()
        || !q["finish_receipt"]["outcome"].is_object()
    {
        return Err(not_reviewable());
    }
    let outcome = &q["finish_receipt"]["outcome"];
    let findings_ok = outcome["findings"]
        .as_array()
        .map(|items| items.iter().all(|finding| finding.is_object()))
        .unwrap_or(false);
    if !findings_ok {
        return Err(not_reviewable());
    }
    // Preserve the original preflight/seed contract.
    if let Ok(failure) = verification_failure(q) {
        return Ok(failure);
    }
    let v = &q["verification"];
    let receipt = &q["finish_receipt"];
    let failure = &v["delivery_failure"];
    let build = &failure["build"];
    let checks = &v["checks"];
    let candidate = text(q, "candidate_commit");
    let checks_ok = checks
        .as_array()
        .map(|items| {
            items.len() == 3
                && CHECKS.iter().all(|id| {
                    items
                        .iter()
                        .any(|check| check["check_id"].as_str() == Some(id))
                })
                && items.iter().all(|check| {
                    matches!(
                        check["status"].as_str(),
                        Some("passed" | "failed" | "not_run")
                    ) && check["head_sha"].as_str() == Some(candidate)
                })
                && items
                    .iter()
                    .any(|check| check["status"].as_str() == Some("failed"))
        })
        .unwrap_or(false);
    let witnessed = outcome["findings"]
        .as_array()
        .map(|items| {
            items.iter().any(|finding| {
                finding["diagnostic_code"].as_str() == Some("verification_failed")
                    && CHECKS.contains(&finding["check_id"].as_str().unwrap_or(""))
                    && is_hex(&finding["evidence_digest"], 64)
            })
        })
        .unwrap_or(false);
    let valid = !q["finish_token"].is_null()
        && receipt["status"].as_str() == Some("handoff")
        && receipt["review_id"].as_str() == Some(&uuid_of(q, "review_id").to_string())
        && outcome["disposition"].as_str() == Some("handoff")
        && outcome["reason"] == q["reason"]
        && outcome["candidate_commit"] == q["candidate_commit"]
        && outcome["gate_manifest_sha256"] == q["gate_manifest_sha256"]
        && outcome["verification"] == *v
        && v["checks_passed"] == json!(false)
        && v["cleanup_confirmed"] == json!(true)
        && key_set(
            failure,
            &[
                "version",
                "tested_candidate",
                "current_main",
                "build",
                "conflict_paths",
            ],
        )
        && is_int(&failure["version"])
        && failure["version"].as_i64() == Some(1)
        && failure["conflict_paths"] == json!([])
        && failure["tested_candidate"].as_str() == Some(candidate)
        && is_hex(&failure["tested_candidate"], 40)
        && is_hex(&failure["current_main"], 40)
        && v["integration_base"] == failure["current_main"]
        && key_set(
            build,
            &["provider", "job", "action_id", "queue_id", "build_number"],
        )
        && build["provider"].as_str() == Some("jenkins")
        && build["job"].as_str() == Some("forge-native-candidate")
        && is_canonical_uuid(&build["action_id"])
        && is_int(&build["build_number"])
        && build["build_number"].as_i64().unwrap_or(0) > 0
        && (build["queue_id"].is_null()
            || is_int(&build["queue_id"]) && build["queue_id"].as_i64().unwrap_or(0) > 0)
        && checks_ok
        && witnessed;
    if !valid {
        return Err(not_reviewable());
    }
    Ok(failure.clone())
}
