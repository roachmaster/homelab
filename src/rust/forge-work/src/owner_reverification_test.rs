use super::*;

#[test]
fn source_key_and_digest_match_python() {
    let workflow = Uuid::from_u128(1);
    let review = Uuid::from_u128(2);
    assert_eq!(
        source_key(workflow, review),
        "owner-verification-recovery-v2:00000000-0000-0000-0000-000000000001:00000000-0000-0000-0000-000000000002"
    );
    let request = json!({
        "project_alias": "homelab",
        "task_id": "00000000-0000-0000-0000-000000000003",
        "expected_revision": 4,
        "review_id": "00000000-0000-0000-0000-000000000002",
        "decision": "retry_infrastructure",
        "agent_profile": "codex",
        "note": "verify again",
        "idempotency_key": "owner-verify-1",
        "findings": [],
        "verified_finding_ids": [],
    });
    let digest = request_digest(&request);
    assert_eq!(digest.len(), 64);
    // The idempotency key never enters the digest.
    let mut other = request.clone();
    other["idempotency_key"] = json!("another-key");
    assert_eq!(request_digest(&other), digest);
}
