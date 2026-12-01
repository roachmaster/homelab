use super::*;

#[test]
fn scope_and_proof_validation() {
    let id = Uuid::nil();
    assert!(RetryScope::new("owner", "homelab", "native_workflow", id).is_ok());
    assert!(RetryScope::new("owner!", "homelab", "native_workflow", id).is_err());
    assert!(RetryScope::new("owner", "homelab", "bogus", id).is_err());
    assert!(validate_proof("review", "source", &"a".repeat(64)).is_ok());
    assert!(validate_proof("bogus", "source", &"a".repeat(64)).is_err());
    assert!(validate_proof("review", "source", &"A".repeat(64)).is_err());
    assert!(validate_proof("review", "bad\nsource", &"a".repeat(64)).is_err());
}
