use super::*;

fn postfix_command() -> NativeCiPostfix {
    NativeCiPostfix::new(
        "homelab".to_string(),
        Uuid::from_u128(1),
        3,
        Uuid::from_u128(2),
        Uuid::from_u128(3),
        Uuid::from_u128(4),
        "a".repeat(40),
        "b".repeat(64),
        "key-1".to_string(),
        "verified fix deployed".to_string(),
    )
    .expect("command")
}

#[test]
fn command_validation() {
    assert!(postfix_command().request()["task_id"].is_string());
    let bad = NativeCiPostfix::new(
        "bad alias".to_string(),
        Uuid::from_u128(1),
        3,
        Uuid::from_u128(2),
        Uuid::from_u128(3),
        Uuid::from_u128(4),
        "a".repeat(40),
        "b".repeat(64),
        "key-1".to_string(),
        "note".to_string(),
    );
    assert_eq!(
        bad.unwrap_err(),
        "Invalid native post-fix command".to_string()
    );
    let bad = NativeCiReprepare::new(
        "homelab".to_string(),
        Uuid::from_u128(1),
        0,
        Uuid::from_u128(2),
        Uuid::from_u128(3),
        "key-1".to_string(),
        "note".to_string(),
    );
    assert!(bad.is_err());
}

#[test]
fn evidence_validation() {
    let proof = json!({
        "cleanup_confirmed": true,
        "checks_executed": 0,
        "matched_m38_policy": true,
    });
    let good = NativePostfixEvidence::new(
        Uuid::from_u128(2),
        "a".repeat(40),
        "c".repeat(64),
        "a".repeat(40),
        "b".repeat(64),
        proof.clone(),
    );
    assert!(good.is_ok());
    let mut ran = proof.clone();
    ran["checks_executed"] = json!(45);
    assert!(NativePostfixEvidence::new(
        Uuid::from_u128(2),
        "a".repeat(40),
        "c".repeat(64),
        "a".repeat(40),
        "b".repeat(64),
        ran,
    )
    .is_err());
}

fn bound_review() -> Value {
    let verification = json!({"checks": [], "cleanup_confirmed": true});
    json!({
        "review_id": "00000000-0000-0000-0000-000000000002",
        "review_no": 7,
        "phase": "local",
        "status": "handoff",
        "reason": POSTFIX_REASON,
        "infrastructure_retries": 20,
        "candidate_commit": "a".repeat(40),
        "gate_manifest_sha256": "d".repeat(64),
        "verification": verification,
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "task_id": "00000000-0000-0000-0000-000000000001",
        "attempt_id": "00000000-0000-0000-0000-000000000005",
        "plan_decision_id": null,
        "scope_plan_decision_id": "00000000-0000-0000-0000-000000000006",
        "reconciliation_receipt_id": "00000000-0000-0000-0000-000000000003",
        "base_revision": "e".repeat(40),
        "workspace_digest": "ws",
        "parent_result_sha256": "f".repeat(64),
    })
}

fn bound_task() -> Value {
    json!({
        "id": "00000000-0000-0000-0000-000000000001",
        "owner_id": "forge-owner",
        "project_alias": "homelab",
        "workflow_id": "00000000-0000-0000-0000-000000000009",
        "latest_attempt_id": "00000000-0000-0000-0000-000000000005",
        "revision": 3,
        "mode": "implement",
        "status": "awaiting_review",
    })
}

fn authority_for(review: &Value) -> BoundPostfixVerificationAuthority {
    BoundPostfixVerificationAuthority::admit(
        BoundPreparationRetryAuthority {
            workflow_id: Uuid::from_u128(9),
            task_id: Uuid::from_u128(1),
            attempt_id: Uuid::from_u128(5),
            revision: 3,
            review_id: Uuid::from_u128(2),
        },
        "forge-owner".to_string(),
        "homelab".to_string(),
        20,
        "a".repeat(40),
        "d".repeat(64),
        sha256_canonical(&review["verification"]),
        source_identity_of(review),
    )
}

#[test]
fn authority_append_binding() {
    let review = bound_review();
    let task = bound_task();
    let authority = authority_for(&review);
    assert!(authority
        .validate_append_rows(&task, &review, Some(7))
        .is_ok());
    assert!(authority
        .validate_append_rows(&task, &review, Some(8))
        .is_err());
    let mut wrong_reason = review.clone();
    wrong_reason["reason"] = json!("no_progress");
    assert!(authority
        .validate_append_rows(&task, &wrong_reason, Some(7))
        .is_err());
    let mut wrong_retries = review.clone();
    wrong_retries["infrastructure_retries"] = json!(19);
    assert!(authority
        .validate_append_rows(&task, &wrong_retries, Some(7))
        .is_err());
    let mut moved = task.clone();
    moved["project_alias"] = json!("other");
    assert!(authority
        .validate_append_rows(&moved, &review, Some(7))
        .is_err());
}
