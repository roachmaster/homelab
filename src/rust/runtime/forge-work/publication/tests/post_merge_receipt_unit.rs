#[path = "support/post_merge_receipt.rs"]
mod fixture;
use forge_work::publication::post_merge::{passed_receipt, validate_request};
use serde_json::json;
#[test]
fn exact_main_result_requires_identity_coverage_all_checks_and_cleanup() {
    let job = fixture::job();
    let request = fixture::request(&job);
    let receipt = fixture::passed(&request);
    assert!(validate_request(&job, &request).is_ok());
    assert!(passed_receipt(&request, &receipt));
    for field in ["failure", "failure_kind", "passed_kinds", "phase_results"] {
        let mut missing = receipt.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(!passed_receipt(&request, &missing), "missing {field}");
    }
    let mut other_policy = request.clone();
    other_policy["gate_manifest_sha256"] = json!("forge-sdlc-jenkins-v4:branch/grok");
    let mut other_receipt = receipt.clone();
    other_receipt["gate_manifest_sha256"] = other_policy["gate_manifest_sha256"].clone();
    assert!(validate_request(&job, &other_policy).is_err());
    assert!(!passed_receipt(&other_policy, &other_receipt));
    for (key, value) in [
        ("action_id", json!(uuid::Uuid::from_u128(90).to_string())),
        ("candidate_commit", json!("d".repeat(40))),
        ("candidate_tree", json!("d".repeat(40))),
        ("expected_main", json!("d".repeat(40))),
        ("branch_scope", json!("detached")),
        ("coverage", json!({})),
        ("failure", json!("cancelled_or_timed_out")),
        ("phase_results", json!([])),
        ("passed_kinds", json!(["tests"])),
        ("checks", json!([])),
        ("cleanup_confirmed", json!(false)),
        ("result_version", json!(3)),
        ("check_receipt_sha256", json!("invalid")),
    ] {
        let mut changed = receipt.clone();
        changed[key] = value;
        assert!(!passed_receipt(&request, &changed), "{key}");
    }
    let mut changed = receipt.clone();
    changed["checks"][0]["returncode"] = json!(1);
    assert!(!passed_receipt(&request, &changed));
}
#[test]
fn frozen_request_rejects_retargeted_commit_action_and_unexpected_fields() {
    let job = fixture::job();
    let request = fixture::request(&job);
    let foreign_uuid = json!(uuid::Uuid::from_u128(90).to_string());
    for (key, value) in [
        ("action_id", foreign_uuid.clone()),
        ("prepare_action_id", foreign_uuid.clone()),
        ("candidate_commit", json!("d".repeat(40))),
        ("candidate_tree", json!("d".repeat(40))),
        ("integration_base", json!("d".repeat(40))),
        ("source_branch", json!("feature/codex")),
        ("branch_scope", json!("detached")),
        ("correlation_id", foreign_uuid),
    ] {
        let mut changed = request.clone();
        changed[key] = value;
        assert!(validate_request(&job, &changed).is_err(), "{key}");
    }
    let mut changed = request;
    changed["unexpected"] = json!(true);
    assert!(validate_request(&job, &changed).is_err());
}
