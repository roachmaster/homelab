use serde_json::Value;
use sha2::{Digest, Sha256};

use forge_work_worker::diagnostic::{diagnostic_text, MAX_DIAGNOSTIC_BYTES};

pub(super) fn validate_main_evidence(
    raw: &[u8],
    log: &[u8],
    request: &Value,
    receipt: &Value,
) -> Result<(Value, String), String> {
    let receipt_sha = format!("{:x}", Sha256::digest(raw));
    if receipt["check_receipt_sha256"].as_str() != Some(receipt_sha.as_str()) {
        return Err("Protected main receipt changed".into());
    }
    let full: Value = serde_json::from_slice(raw).map_err(|_| "Invalid protected main receipt")?;
    for key in [
        "action_id",
        "workflow_id",
        "candidate_commit",
        "candidate_tree",
        "branch_scope",
        "gate_manifest_sha256",
        "verification_profile",
        "correlation_id",
    ] {
        if full[key] != request[key] {
            return Err("Protected main identity changed".into());
        }
    }
    if full["expected_main"] != request["integration_base"]
        || full["checks"] != receipt["checks"]
        || full["coverage"] != receipt["coverage"]
        || full["version"] != receipt["result_version"]
        || full["cleanup_confirmed"] != true
    {
        return Err("Protected main evidence changed".into());
    }
    if request["verification_profile"] == forge_ci_common::native_policy::NATIVE_PROFILE
        && receipt["result"] == "SUCCESS"
    {
        forge_ci_common::native_policy::verify_main_release_receipt(
            &full,
            request["action_id"].as_str().unwrap_or_default(),
            request["candidate_commit"].as_str().unwrap_or_default(),
        )?;
    }
    let log_sha = format!("{:x}", Sha256::digest(log));
    if full["log_sha256"].as_str() != Some(log_sha.as_str())
        || full["log_sha256"] != receipt["log_sha256"]
    {
        return Err("Protected main log changed".into());
    }
    Ok((full, receipt_sha))
}

/// Main-only diagnostic projection; generic diagnostics retain their head semantics.
pub(super) fn failed_check_diagnostic(request: &Value, receipt: &Value, summary: &str) -> String {
    let failed: Vec<_> = receipt["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|check| Some((check["index"].as_i64()?, check["returncode"].as_i64()?)))
        .filter(|(_, code)| *code != 0)
        .collect();
    if failed.is_empty() {
        return diagnostic_text(summary, MAX_DIAGNOSTIC_BYTES);
    }
    let mut header = format!(
        "Main verification failed: action {}",
        request["action_id"].as_str().unwrap_or_default()
    );
    for (index, code) in failed {
        header.push_str(&format!("; fixed check {index}, exit {code}"));
    }
    let marker = "\n[bounded diagnostic tail]\n";
    let mut prefix = diagnostic_text(&header, MAX_DIAGNOSTIC_BYTES - marker.len() - 1);
    prefix.push_str(marker);
    let clean = diagnostic_text(summary, summary.len());
    let mut begin = clean
        .len()
        .saturating_sub(MAX_DIAGNOSTIC_BYTES - prefix.len());
    while !clean.is_char_boundary(begin) {
        begin += 1;
    }
    prefix.push_str(&clean[begin..]);
    prefix
}
