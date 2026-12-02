use super::*;

#[test]
fn reference_matches_uses_typed_fields() {
    // A snapshot whose identity was built from known inputs.
    let artifact = ArtifactManifest::new(Vec::new()).unwrap();
    let policy = VerificationPolicySnapshot::from_dict(&json!({
        "name": "forge-native-ci", "revision": "content-v2",
        "plan": {"profile": "p", "scope": "branch", "checks": [], "labels": [], "logical_checks": [], "phases": []},
        "required_hosted_checks": [], "native_protected_source": artifact.to_dict(),
        "jenkins_protected_source": artifact.to_dict(),
        "executor": {"provider": "jenkins", "verifier_sha256": "x"},
    }))
    .unwrap();
    let generation = Uuid::parse_str("123e4567-e89b-42d3-a456-426614174000").unwrap();
    let identity =
        VerificationIdentity::new(&artifact.artifact_id(), &policy.policy_sha256(), generation)
            .unwrap();
    let snapshot = json!({
        "version": VERSION,
        "scope": {"review_id": "123e4567-e89b-42d3-a456-426614174000"},
        "identity": identity.to_dict(),
    });
    let reference = NativeVerificationIdentityProvider::reference(&snapshot).unwrap();
    assert!(NativeVerificationIdentityProvider::reference_matches(
        &reference, &snapshot
    ));
    let mut changed = reference.clone();
    changed["artifact_id"] = json!("0".repeat(64));
    assert!(!NativeVerificationIdentityProvider::reference_matches(
        &changed, &snapshot
    ));
}
