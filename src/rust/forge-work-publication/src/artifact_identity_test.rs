use super::*;

fn entry(path: &str, size: i64) -> ArtifactEntry {
    ArtifactEntry::new(path, "100644", size, &"a".repeat(64)).unwrap()
}

#[test]
fn manifest_sorts_and_rejects_conflicts() {
    let manifest = ArtifactManifest::new(vec![entry("b.txt", 1), entry("a.txt", 2)]).unwrap();
    assert_eq!(manifest.entries[0].path, "a.txt");
    assert_eq!(manifest.artifact_id().len(), 64);
    let roundtrip = ArtifactManifest::from_bytes(&manifest.canonical_bytes()).unwrap();
    assert_eq!(roundtrip, manifest);
    assert!(ArtifactManifest::new(vec![entry("a", 1), entry("a/b", 1)]).is_err());
    assert!(ArtifactManifest::new(vec![entry("a", 1), entry("a", 1)]).is_err());
    assert!(validate_path("/abs").is_err());
    assert!(validate_path("a/../b").is_err());
    assert!(validate_path("a\\b").is_err());
    assert!(ArtifactEntry::new("a", "100644", 1, "zz").is_err());
}

#[test]
fn policy_snapshot_normalizes_and_hashes() {
    let snapshot =
        VerificationPolicySnapshot::from_dict(&json!({"b": [1, 2.5, true, null], "a": {}}))
            .unwrap();
    let parsed = VerificationPolicySnapshot::parse_dict(&snapshot.to_dict()).unwrap();
    assert_eq!(parsed, snapshot);
    assert_eq!(snapshot.policy_sha256().len(), 64);
    assert!(VerificationPolicySnapshot::from_dict(&json!([1])).is_err());
    // Depth beyond 32 is refused.
    let mut deep = json!(1);
    for _ in 0..40 {
        deep = json!({"x": deep});
    }
    assert!(VerificationPolicySnapshot::from_dict(&deep).is_err());
}

#[test]
fn verification_identity_forms() {
    let generation = Uuid::parse_str("12345678-1234-5678-1234-567812345678").unwrap();
    let identity = VerificationIdentity::new(&"a".repeat(64), &"b".repeat(64), generation).unwrap();
    assert!(identity.matches_id(&identity.verification_id()));
    assert!(identity.matches_id(&identity.verification_uuid().to_string()));
    assert!(!identity.matches_id(&"c".repeat(64)));
    assert!(!identity.matches_id("not-a-uuid"));
    let roundtrip = VerificationIdentity::from_bytes(&identity.canonical_bytes()).unwrap();
    assert_eq!(roundtrip, identity);
    assert!(VerificationIdentity::new(&"a".repeat(64), &"b".repeat(64), Uuid::nil()).is_err());
}
