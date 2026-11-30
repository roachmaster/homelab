use super::*;
use serde_json::json;

fn common() -> Value {
    json!({
        "version": 1,
        "policy": AUTHOR_HANDOFF_POLICY,
        "workflow_id": "11111111-1111-1111-1111-111111111111",
        "task_id": "22222222-2222-2222-2222-222222222222",
        "attempt_id": "33333333-3333-3333-3333-333333333333",
        "source_author_profile": "agy-primary",
        "target_author_profile": "codex-primary",
        "action_id": "44444444-4444-4444-4444-444444444444",
        "intent_sha256": "a".repeat(64),
        "original_snapshot_sha256": "b".repeat(64),
    })
}

#[test]
fn peer_and_build_bindings() {
    let mut peer = common();
    peer["workflow_feedback_review_id"] = json!("55555555-5555-5555-5555-555555555555");
    peer["workflow_feedback_sha256"] = json!("c".repeat(64));
    let lease = json!({
        "agent_profile": "codex-primary",
        "workflow_id": "11111111-1111-1111-1111-111111111111",
        "task_id": "22222222-2222-2222-2222-222222222222",
        "attempt_id": "33333333-3333-3333-3333-333333333333",
        "workflow_feedback_review_id": "55555555-5555-5555-5555-555555555555",
        "workflow_feedback_sha256": "c".repeat(64),
    });
    let parsed = parse_author_handoff(&peer, &lease, "agy-primary", "peer").unwrap();
    assert!(matches!(parsed, AuthorHandoffContext::Peer(_)));
    // The new author cannot be the source author.
    assert!(parse_author_handoff(&peer, &lease, "codex-primary", "peer").is_err());

    let mut build = common();
    build["feedback_id"] = json!("66666666-6666-6666-6666-666666666666");
    build["feedback_sha256"] = json!("d".repeat(64));
    build["parent_attempt_id"] = json!("77777777-7777-7777-7777-777777777777");
    build["resume_attempt_id"] = json!("88888888-8888-8888-8888-888888888888");
    build["resume_workspace_digest"] = json!("e".repeat(64));
    build["feedback_workspace_digest"] = json!("f".repeat(64));
    let mut build_lease = lease.clone();
    build_lease["feedback_id"] = json!("66666666-6666-6666-6666-666666666666");
    build_lease["feedback_sha256"] = json!("d".repeat(64));
    build_lease["resume_attempt_id"] = json!("88888888-8888-8888-8888-888888888888");
    build_lease["resume_workspace_digest"] = json!("e".repeat(64));
    let parsed = parse_author_handoff(&build, &build_lease, "agy-primary", "build").unwrap();
    assert!(matches!(parsed, AuthorHandoffContext::Build(_)));
}
