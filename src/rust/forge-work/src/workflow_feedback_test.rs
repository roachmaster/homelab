use super::*;
use serde_json::json;

#[test]
fn linked_input_requires_all_bindings() {
    let lease = json!({
        "parent_task_id": "11111111-1111-1111-1111-111111111111",
        "repair_source_review_id": "22222222-2222-2222-2222-222222222222",
        "feedback_id": "33333333-3333-3333-3333-333333333333",
        "feedback_sha256": "a".repeat(64),
        "repair_candidate_commit": "b".repeat(40),
        "base_revision": "b".repeat(40),
    });
    assert!(linked_candidate_input(&lease, None));
    assert!(!linked_candidate_input(
        &lease,
        Some("c".repeat(40).as_str())
    ));
    let mut broken = lease.clone();
    broken["feedback_id"] = json!(null);
    assert!(!linked_candidate_input(&broken, None));
}

#[test]
fn envelope_gate_rejects_bad_shapes() {
    let lease = json!({
        "workflow_feedback_sha256": "a".repeat(64),
        "workflow_feedback_review_id": "11111111-1111-1111-1111-111111111111",
        "workflow_review_id": null,
    });
    let error = validate_workflow_feedback(&lease, &json!({}), None, None)
        .expect_err("empty envelope rejected");
    assert_eq!(error.check.as_deref(), Some("feedback.envelope"));
}
