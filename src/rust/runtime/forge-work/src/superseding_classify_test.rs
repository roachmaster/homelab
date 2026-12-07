use super::*;
use crate::peer_review::parse_review_target;

fn admitted_target() -> (String, Value) {
    let source = "the plan text";
    let plan_content = "the approved plan";
    let candidate = "c".repeat(40);
    let target = json!({
        "version": 1,
        "workflow_id": "11111111-1111-1111-1111-111111111111",
        "workflow_review_id": "22222222-2222-2222-2222-222222222222",
        "policy_digest": "a".repeat(64),
        "target_kind": "code",
        "reviewer_task_id": "33333333-3333-3333-3333-333333333333",
        "author_profile": "codex-author",
        "reviewer_profile": "codex-reviewer",
        "source_task_id": "44444444-4444-4444-4444-444444444444",
        "source_attempt_id": "55555555-5555-5555-5555-555555555555",
        "source_result_sha256": crate::canonical::sha256_hex(source.as_bytes()),
        "source_revision": 1,
        "base_revision": candidate,
        "plan_revision": 0,
        "plan_decision_id": "66666666-6666-6666-6666-666666666666",
        "review_id": "77777777-7777-7777-7777-777777777777",
        "candidate_commit": candidate,
        "gate_manifest_sha256": "d".repeat(64),
        "workspace_digest": "e".repeat(64),
        "integration_base": "f".repeat(40),
        "source_text": source,
        "request_prompt": "review it",
        "acceptance_criteria": "",
        "findings": [{"finding_id": "f1", "category": "source", "summary": "a bug"}],
        "verification": {
            "checks_passed": true, "toolchain": "stable",
            "checks": [{"check_id": "make-ci", "status": "passed", "head_sha": candidate}],
        },
        "approved_plan": {
            "attempt_id": "88888888-8888-8888-8888-888888888888",
            "sha256": crate::canonical::sha256_hex(plan_content.as_bytes()),
            "content": plan_content,
        },
    });
    let raw = serde_json::to_string(&target).unwrap();
    let sha = crate::canonical::sha256_hex(raw.as_bytes());
    let parsed = parse_review_target(raw.as_bytes(), &sha).unwrap();
    (sha, parsed)
}

fn verdict(sha: &str, decision: &str, attested: Vec<&str>) -> String {
    serde_json::to_string(&json!({
        "version": 1,
        "workflow_id": "11111111-1111-1111-1111-111111111111",
        "workflow_review_id": "22222222-2222-2222-2222-222222222222",
        "target_kind": "code",
        "source_task_id": "44444444-4444-4444-4444-444444444444",
        "source_attempt_id": "55555555-5555-5555-5555-555555555555",
        "source_result_sha256": crate::canonical::sha256_hex("the plan text".as_bytes()),
        "source_revision": 1,
        "context_sha256": sha,
        "decision": decision,
        "summary": "notes",
        "findings": if decision == "revise" {
            json!([{"finding_id": "f2", "category": "source", "summary": "wrong"}])
        } else {
            json!([])
        },
        "attested_finding_ids": attested,
    }))
    .unwrap()
}

#[test]
fn classifiers_recognize_only_the_narrow_defects() {
    let (sha, target) = admitted_target();
    // Context transcription: an approve that is otherwise valid.
    let wrong_context = verdict(&"0".repeat(64), "approve", vec!["f1"]);
    let defect = classify_context_transcription(&wrong_context, &target).expect("defect");
    assert_eq!(defect["reason"], json!("context_digest_transcription"));
    assert_eq!(defect["actual_length"], json!(64));
    // The correct verdict classifies as nothing.
    let good = verdict(&sha, "approve", vec!["f1"]);
    assert!(classify_context_transcription(&good, &target).is_none());
    // Revision attestations: a revise carrying the open ID.
    let misplaced = verdict(&sha, "revise", vec!["f1"]);
    let defect = classify_revision_attestations(&misplaced, &target).expect("defect");
    assert_eq!(defect["reason"], json!("revision_attestations_not_empty"));
    assert_eq!(defect["actual_count"], json!(1));
    // An approve never classifies as a revision defect.
    assert!(classify_revision_attestations(&good, &target).is_none());
}

#[test]
fn correction_note_bounds() {
    let note = correction_note(&["f1".to_string()], &["f1".to_string()], &"a".repeat(64));
    assert!(note.contains("Required IDs: f1. Missing IDs: f1."));
    let many: Vec<String> = (0..200).map(|i| format!("finding-{i:03}")).collect();
    let note = correction_note(&many, &many, &"a".repeat(64));
    assert!(note.len() <= 2048);
    assert!(note.contains("Exact required IDs (200)"));
    assert_eq!(
        correction_source_key(
            &uuid::Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap(),
            &uuid::Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap(),
        ),
        "peer-reviewer-correction:11111111-1111-1111-1111-111111111111:22222222-2222-2222-2222-222222222222"
    );
}
