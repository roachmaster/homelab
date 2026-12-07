use super::*;

use serde_json::json;
use uuid::Uuid;

use super::command::valid_key;
use super::digests::digests_from_resume_request;
use crate::execution_policy::sha256_canonical;

#[test]
fn authority_and_key_shapes() {
    let authority = BoundReviewerCorrectionAuthority {
        workflow_id: Uuid::new_v4(),
        peer_id: Uuid::new_v4(),
        task_id: Uuid::new_v4(),
        attempt_id: Uuid::new_v4(),
        revision: 2,
        target_sha256: "a".repeat(64),
    };
    let task = json!({
        "workflow_id": authority.workflow_id.to_string(),
        "workflow_review_id": authority.peer_id.to_string(),
        "id": authority.task_id.to_string(),
        "latest_attempt_id": authority.attempt_id.to_string(),
        "revision": 2,
        "mode": "review",
        "status": "awaiting_review",
    });
    assert!(authority.validate(&task, "reviewer_correction").is_ok());
    assert!(authority.validate(&task, "author_handoff").is_err());
    assert!(valid_key("owner.resume-1"));
    assert!(!valid_key("bad key"));
    assert!(!valid_key(""));
}

#[test]
fn resume_digest_shape() {
    let digest = resume_intent_digest(
        "homelab",
        "11111111-1111-1111-1111-111111111111",
        3,
        "codex-reviewer",
        "22222222-2222-2222-2222-222222222222",
        "note",
    );
    assert_eq!(digest.len(), 64);
    let doc = json!({
        "project_alias": "homelab",
        "task_id": "11111111-1111-1111-1111-111111111111",
        "expected_revision": 3,
        "agent_profile": "codex-reviewer",
        "reconciliation_receipt_id": "22222222-2222-2222-2222-222222222222",
        "note": "note",
    });
    let current = sha256_canonical(&doc);
    assert_ne!(digest, current);
    assert_eq!(digests_from_resume_request(&doc), Some((digest, current)));
}
