use super::*;

#[test]
fn scope_validation() {
    assert!(PostfixCompletionScope::new(
        "forge-owner".to_string(),
        "homelab".to_string(),
        Uuid::from_u128(1),
        Uuid::from_u128(2),
    )
    .is_ok());
    assert!(PostfixCompletionScope::new(
        "bad owner".to_string(),
        "homelab".to_string(),
        Uuid::from_u128(1),
        Uuid::from_u128(2),
    )
    .is_err());
}

#[test]
fn pass_evidence_validation() {
    let proof = json!({"checks_passed": true, "cleanup_confirmed": true});
    assert!(NativePostfixPassEvidence::new(
        Uuid::from_u128(1),
        Uuid::from_u128(2),
        Uuid::from_u128(3),
        "a".repeat(40),
        "b".repeat(64),
        "c".repeat(64),
        proof.clone(),
    )
    .is_ok());
    let mut failed = proof.clone();
    failed["checks_passed"] = json!(false);
    assert!(NativePostfixPassEvidence::new(
        Uuid::from_u128(1),
        Uuid::from_u128(2),
        Uuid::from_u128(3),
        "a".repeat(40),
        "b".repeat(64),
        "c".repeat(64),
        failed,
    )
    .is_err());
}
