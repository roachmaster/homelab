use super::*;
use serde_json::json;

#[test]
fn findings_normalize_and_public_status_is_strict() {
    let raw = json!([{"finding_id": "f1", "category": "source", "summary": "a bug"}]);
    let findings = validate_findings(&raw, false).unwrap();
    assert_eq!(findings[0]["status"], json!("open"));
    assert_eq!(findings[0]["check_id"], json!(""));
    let verified = json!([{
        "finding_id": "f1", "category": "source", "summary": "a bug", "status": "verified",
    }]);
    assert!(validate_findings(&verified, false).is_ok());
    assert!(validate_findings(&verified, true).is_err());
    let duplicate = json!([
        {"finding_id": "f1", "category": "source", "summary": "x"},
        {"finding_id": "f1", "category": "source", "summary": "y"},
    ]);
    assert!(validate_findings(&duplicate, false).is_err());
}

#[test]
fn feedback_round_trip_through_parse() {
    let doc = json!({
        "version": 1,
        "feedback_id": "11111111-1111-1111-1111-111111111111",
        "task_id": "22222222-2222-2222-2222-222222222222",
        "parent_attempt_id": "33333333-3333-3333-3333-333333333333",
        "plan_decision_id": null,
        "source_revision": 1,
        "parent_result_sha256": "a".repeat(64),
        "reconciliation_receipt_id": "44444444-4444-4444-4444-444444444444",
        "workspace_digest": "b".repeat(64),
        "candidate_commit": "c".repeat(40),
        "integration_base": "d".repeat(40),
        "gate_manifest_sha256": "e".repeat(64),
        "round": 0,
        "disposition": "repair",
        "agent_profile": "codex-primary",
        "summary": "fix it",
        "findings": [{"finding_id": "f1", "category": "source", "summary": "a bug"}],
    });
    let raw = serde_json::to_string(&doc).unwrap();
    let sha = sha256_hex(raw.as_bytes());
    let parsed = parse_feedback_json(&raw, &sha).unwrap();
    assert_eq!(parsed["findings"][0]["status"], json!("open"));
    assert!(parse_feedback_json(&raw, &"0".repeat(64)).is_err());
}
