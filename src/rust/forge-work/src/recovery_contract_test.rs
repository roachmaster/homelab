use super::*;

const ARGS: [&str; 9] = [
    "11111111-1111-1111-1111-111111111111",
    "22222222-2222-2222-2222-222222222222",
    "33333333-3333-3333-3333-333333333333",
    "44444444-4444-4444-4444-444444444444",
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "55555555-5555-5555-5555-555555555555",
    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "66666666-6666-6666-6666-666666666666",
    "cccccccccccccccccccccccccccccccccccccccc",
];

#[test]
fn note_bytes_match_the_python_value() {
    // Pinned against work_context_recovery_contract.make_recovery_note.
    let note = make_recovery_note(
        ARGS[0], ARGS[1], ARGS[2], ARGS[3], ARGS[4], ARGS[5], ARGS[6], ARGS[7], ARGS[8],
    )
    .unwrap();
    assert_eq!(
        note,
        "FORGE_FEEDBACK_RECOVERY_V1:{\"base_revision\":\"cccccccccccccccccccccccccccccccccccccccc\",\"feedback_id\":\"44444444-4444-4444-4444-444444444444\",\"feedback_parent_attempt_id\":\"55555555-5555-5555-5555-555555555555\",\"feedback_sha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"policy\":\"forge-native-feedback-recovery-v1\",\"reconciliation_receipt_id\":\"66666666-6666-6666-6666-666666666666\",\"stopped_attempt_id\":\"33333333-3333-3333-3333-333333333333\",\"task_id\":\"22222222-2222-2222-2222-222222222222\",\"workflow_id\":\"11111111-1111-1111-1111-111111111111\",\"workspace_digest\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}"
    );
}

fn lease_and_feedback() -> (Value, Value) {
    let lease = json!({
        "mode": "implement",
        "workflow_id": ARGS[0],
        "workflow_review_id": null,
        "task_id": ARGS[1],
        "resume_attempt_id": ARGS[2],
        "feedback_id": ARGS[3],
        "feedback_sha256": ARGS[4],
        "resume_workspace_digest": ARGS[6],
        "base_revision": ARGS[8],
        "plan_decision_id": "77777777-7777-7777-7777-777777777777",
        "recipe": {"version": 2, "resource_profile": "forge-coding-v10", "backend": "codex", "policy_digest": "d".repeat(64)},
    });
    let feedback = json!({
        "workspace_digest_kind": "native_receipt",
        "plan_decision_id": "77777777-7777-7777-7777-777777777777",
        "parent_attempt_id": ARGS[5],
        "feedback_id": ARGS[3],
        "task_id": ARGS[1],
        "workspace_digest": ARGS[6],
    });
    (lease, feedback)
}

#[test]
fn note_validates_against_its_lease() {
    let note = make_recovery_note(
        ARGS[0], ARGS[1], ARGS[2], ARGS[3], ARGS[4], ARGS[5], ARGS[6], ARGS[7], ARGS[8],
    )
    .unwrap();
    let (lease, feedback) = lease_and_feedback();
    let always = |_: Option<&str>, _: Option<&str>, _: Option<&str>| true;
    assert!(validate_recovery_note(&note, &lease, &feedback, &always));
    let never = |_: Option<&str>, _: Option<&str>, _: Option<&str>| false;
    assert!(!validate_recovery_note(&note, &lease, &feedback, &never));
    // A tampered digest no longer reserializes to the same note.
    let tampered = note.replace("aaaa", "aaab");
    assert!(!validate_recovery_note(
        &tampered, &lease, &feedback, &always
    ));
    // Wrong mode refuses.
    let mut wrong_mode = lease.clone();
    wrong_mode["mode"] = json!("plan");
    assert!(!validate_recovery_note(
        &note,
        &wrong_mode,
        &feedback,
        &always
    ));
}
