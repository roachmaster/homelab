use super::*;

fn uuid(n: u8) -> String {
    format!("{n:08x}-0000-0000-0000-000000000000")
}

fn plan_target() -> serde_json::Value {
    let source = "the external plan";
    serde_json::json!({
        "version": 1, "kind": "external_database_review",
        "workflow_id": uuid(1), "review_id": uuid(2), "reviewer_task_id": uuid(3),
        "reviewer_profile": "codex-reviewer", "target_kind": "plan",
        "source_task_id": uuid(4), "source_assignment_id": uuid(5),
        "source_sha256": sha256_hex(source.as_bytes()), "source_revision": 1,
        "source_base_revision": "a".repeat(40), "review_base_revision": "b".repeat(40),
        "request_prompt": "review", "acceptance_criteria": "",
        "source_content": source, "approved_plan": null, "candidate": null,
        "required_attestations": [],
    })
}

fn digest(raw: &str) -> String {
    sha256_hex(raw.as_bytes())
}

#[test]
fn plan_target_tail() {
    let target = plan_target();
    let raw = serde_json::to_string(&target).unwrap();
    assert!(validate_target(&raw, &digest(&raw)).is_ok());
    // A v2 plan target is refused (identity is code-only).
    let mut v2 = plan_target();
    v2["version"] = serde_json::json!(2);
    let raw = serde_json::to_string(&v2).unwrap();
    assert_eq!(
        validate_target(&raw, &digest(&raw)).unwrap_err(),
        "Content identity protocol applies only to code targets"
    );
    // Attestations must be identifiers.
    let mut bad = plan_target();
    bad["required_attestations"] = serde_json::json!(["ok", "not ok!"]);
    let raw = serde_json::to_string(&bad).unwrap();
    assert_eq!(
        validate_target(&raw, &digest(&raw)).unwrap_err(),
        "Plan target carries code authority"
    );
}

#[test]
fn code_target_integration_tail() {
    let authored = serde_json::json!({
        "base_revision": "a".repeat(40),
        "candidate_commit": "c".repeat(40),
        "candidate_tree": "d".repeat(40),
    });
    let source = serde_json::to_string(&authored).unwrap();
    let plan_content = "the approved plan";
    let mut target = plan_target();
    target["target_kind"] = serde_json::json!("code");
    target["source_content"] = serde_json::json!(source);
    target["source_sha256"] = serde_json::json!(sha256_hex(source.as_bytes()));
    target["approved_plan"] = serde_json::json!({
        "assignment_id": uuid(6), "sha256": sha256_hex(plan_content.as_bytes()),
        "content": plan_content,
    });
    target["candidate"] = serde_json::json!({
        "candidate_commit": "b".repeat(40), "candidate_tree": "e".repeat(40),
        "integration_base": "f".repeat(40),
        "prepare_action_id": uuid(7),
        "author_candidate_commit": "c".repeat(40),
        "source_integration": {
            "version": 1,
            "prepare_action_id": uuid(7),
            "source_base_revision": "a".repeat(40),
            "source_candidate_commit": "c".repeat(40),
            "source_candidate_tree": "d".repeat(40),
            "integration_base": "f".repeat(40),
            "candidate_tree": "e".repeat(40),
        },
    });
    let raw = serde_json::to_string(&target).unwrap();
    assert!(validate_target(&raw, &digest(&raw)).is_ok());
    // Break the integration binding: candidate tree differs.
    let mut broken = target.clone();
    broken["candidate"]["source_integration"]["candidate_tree"] = serde_json::json!("0".repeat(40));
    let raw = serde_json::to_string(&broken).unwrap();
    assert_eq!(
        validate_target(&raw, &digest(&raw)).unwrap_err(),
        "External review integration lost its immutable author source"
    );
    // A v2 target without a content identity is refused by name.
    let mut v2 = target.clone();
    v2["version"] = serde_json::json!(2);
    v2["candidate"]
        .as_object_mut()
        .unwrap()
        .remove("source_integration");
    v2["candidate"]["identity_protocol"] = serde_json::json!("content-v2");
    let raw = serde_json::to_string(&v2).unwrap();
    assert_eq!(
        validate_target(&raw, &digest(&raw)).unwrap_err(),
        "Invalid external content identity"
    );
}
