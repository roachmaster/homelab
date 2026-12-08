//! Validate historical v2/v3 main receipts and select the native verifier for current releases.
use super::get_str;
use crate::portal_release_actor::config::{main_checks, v3_main_checks, v3_main_phases};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) fn verify(
    result: &Value,
    job: &Value,
    ci_action: &str,
    profile: &str,
) -> Result<(), String> {
    if profile == "forge-sdlc-jenkins-v4" {
        forge_ci_common::native_policy::verify_main_release_receipt(
            result,
            ci_action,
            get_str(job, "commit_sha").unwrap_or(""),
        )?;
        if result["candidate_tree"] != job["tree_sha"]
            || result["gate_manifest_sha256"] != job["gate_manifest_sha256"]
        {
            return Err("Main receipt differs from release tree or gate".into());
        }
        return Ok(());
    }
    if !matches!(profile, "forge-sdlc-jenkins-v2" | "forge-sdlc-jenkins-v3") {
        return Err("Unsupported full main proof".to_string());
    }
    let version = if profile == "forge-sdlc-jenkins-v3" {
        3
    } else {
        2
    };
    let commands = if version == 3 {
        v3_main_checks()
    } else {
        main_checks()
    };
    if version == 3 {
        let phases = v3_main_phases();
        let kinds: BTreeSet<String> = phases
            .iter()
            .filter_map(|row| row.get("kind").and_then(Value::as_str).map(str::to_string))
            .collect();
        let expected_kinds: Vec<Value> = kinds
            .iter()
            .map(|kind| Value::String(kind.clone()))
            .collect();
        if result.get("phase_results") != Some(&Value::Array(phases))
            || result.get("failure_kind") != Some(&Value::Null)
            || result.get("passed_kinds") != Some(&Value::Array(expected_kinds))
        {
            return Err("Release requires every exact protected v3 phase".to_string());
        }
    }
    let expected: [(&str, Value); 8] = [
        ("action_id", Value::String(ci_action.to_string())),
        (
            "candidate_commit",
            Value::String(get_str(job, "commit_sha").unwrap_or("").to_string()),
        ),
        (
            "candidate_tree",
            Value::String(get_str(job, "tree_sha").unwrap_or("").to_string()),
        ),
        (
            "expected_main",
            Value::String(get_str(job, "commit_sha").unwrap_or("").to_string()),
        ),
        (
            "gate_manifest_sha256",
            Value::String(
                get_str(job, "gate_manifest_sha256")
                    .unwrap_or("")
                    .to_string(),
            ),
        ),
        ("branch_scope", Value::String("main".to_string())),
        ("verification_profile", Value::String(profile.to_string())),
        ("status", Value::String("passed".to_string())),
    ];
    let checks_expected: Vec<Value> = commands
        .iter()
        .enumerate()
        .map(|(index, argv)| {
            json!({
                "index": index,
                "argv": argv,
                "returncode": 0,
            })
        })
        .collect();
    let checks_ok = result
        .get("checks")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter().all(|row| {
                row.get("index").map(Value::is_i64).unwrap_or(false)
                    && row.get("returncode").map(Value::is_i64).unwrap_or(false)
            })
        })
        .unwrap_or(false);
    if expected
        .iter()
        .any(|(key, value)| result.get(*key) != Some(value))
        || result.get("version") != Some(&json!(version))
        || !result.get("version").map(Value::is_i64).unwrap_or(false)
        || result.get("cleanup_confirmed") != Some(&Value::Bool(true))
        || result.get("checks") != Some(&Value::Array(checks_expected))
        || !checks_ok
        || result.get("coverage")
            != Some(&json!({
                "scope": "main",
                "browser": "required",
                "database": "required_zero_skips",
                "backend_suites": "all_four",
            }))
    {
        return Err("Release requires exact full main verification and cleanup".to_string());
    }
    Ok(())
}
