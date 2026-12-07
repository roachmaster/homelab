use serde_json::{json, Value};

use crate::publication::ci_contract::CiGateContractFactory;
use crate::publication::ci_contract::SCOPED_PROFILE;
use crate::publication::ci_phases::EVENT_PROFILE;

use super::request::is_hex64;

/// A Jenkins status alone cannot establish a source-bound
/// main proof.
pub fn passed_receipt(request: &Value, receipt: &Value) -> bool {
    if !receipt.is_object() {
        return false;
    }
    let profile = request["verification_profile"].as_str().unwrap_or_default();
    if profile != SCOPED_PROFILE && !crate::publication::ci_phases::is_event_profile(profile) {
        return false;
    }
    let plan = match (CiGateContractFactory {
        profile: profile.to_string(),
    })
    .create()
    .plan("main")
    {
        Ok(plan) => plan,
        Err(_) => return false,
    };
    let expected = json!({
        "action_id": request["action_id"],
        "workflow_id": request["workflow_id"],
        "project_alias": request["project_alias"],
        "candidate_commit": request["candidate_commit"],
        "candidate_tree": request["candidate_tree"],
        "expected_main": request["integration_base"],
        "gate_manifest_sha256": request["gate_manifest_sha256"],
        "verification_profile": profile,
        "branch_scope": "main",
        "correlation_id": request["correlation_id"],
        "provider": "jenkins",
        "result": "SUCCESS",
        "coverage": plan.coverage(),
    });
    for (key, value) in expected.as_object().unwrap() {
        if receipt.get(key) != Some(value) {
            return false;
        }
    }
    if profile == forge_ci_common::native_policy::NATIVE_PROFILE
        && (forge_ci_common::native_policy::verify_passing_main_phases(receipt).is_err()
            || !forge_ci_common::native_policy::native_gate_contract("main")
                .is_ok_and(|contract| receipt["gate_manifest_sha256"] == contract))
    {
        return false;
    }
    let result_version = plan.result_version();
    if receipt["version"].as_i64() != Some(result_version)
        || receipt["result_version"].as_i64() != Some(result_version)
        || receipt["cleanup_confirmed"] != Value::Bool(true)
    {
        return false;
    }
    for key in ["check_receipt_sha256", "log_sha256", "bundle_sha256"] {
        if !is_hex64(receipt[key].as_str().unwrap_or_default()) {
            return false;
        }
    }
    let expected_checks: Vec<Value> = plan
        .checks
        .iter()
        .enumerate()
        .map(|(index, command)| json!({"index": index, "argv": command, "returncode": 0}))
        .collect();
    if receipt["checks"] != Value::Array(expected_checks) {
        return false;
    }
    receipt["checks"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .all(|row| row["index"].is_i64() && row["returncode"].is_i64())
        })
        .unwrap_or(false)
}

/// Cleanup for another action cannot release this action's
/// ownership.
pub fn stopped_receipt(request: &Value, receipt: &Value) -> bool {
    if !receipt.is_object() || receipt["provider"].as_str() != Some("jenkins") {
        return false;
    }
    let profile = request["verification_profile"].as_str().unwrap_or_default();
    if profile != SCOPED_PROFILE && !crate::publication::ci_phases::is_event_profile(profile) {
        return false;
    }
    let proof = receipt["cleanup_confirmed"] == Value::Bool(true)
        && is_hex64(receipt["check_receipt_sha256"].as_str().unwrap_or_default());
    if receipt["target_action_id"] == request["action_id"] {
        return receipt["process_started"] == Value::Bool(false) || proof;
    }
    let expected = json!({
        "action_id": request["action_id"],
        "workflow_id": request["workflow_id"],
        "project_alias": request["project_alias"],
        "candidate_commit": request["candidate_commit"],
        "candidate_tree": request["candidate_tree"],
        "expected_main": request["integration_base"],
        "gate_manifest_sha256": request["gate_manifest_sha256"],
        "verification_profile": profile,
        "branch_scope": "main",
        "correlation_id": request["correlation_id"],
    });
    let version: i64 = if profile == forge_ci_common::native_policy::NATIVE_PROFILE {
        4
    } else if profile == EVENT_PROFILE {
        3
    } else {
        2
    };
    proof
        && receipt["version"].as_i64() == Some(version)
        && expected
            .as_object()
            .unwrap()
            .iter()
            .all(|(key, value)| receipt.get(key) == Some(value))
}
