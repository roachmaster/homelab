use super::*;

#[test]
fn manifest_and_identity_match_python() {
    // All values pinned against work_artifact_identity.
    let manifest = ArtifactManifest::new(vec![
        ArtifactEntry::new("src/main.rs", "100644", 12, &"a".repeat(64)).unwrap(),
        ArtifactEntry::new("README.md", "100644", 3, &"b".repeat(64)).unwrap(),
    ])
    .unwrap();
    assert_eq!(manifest.entries[0].path, "README.md");
    assert_eq!(
        manifest.artifact_id(),
        "c343e7d040d3f5e2620f2a2ff77f024e3faecabca95dadb362f7b0c32ed5bd21"
    );
    let identity = VerificationIdentity::new(
        &"a".repeat(64),
        &"b".repeat(64),
        uuid::Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap(),
    )
    .unwrap();
    assert_eq!(
        identity.verification_id(),
        "12e2d985d9018ce385baf7d61e78743bf608c6a983ec7d104e9cc57c9b1973ff"
    );
    assert_eq!(
        identity.verification_uuid().to_string(),
        "488ce0b6-907d-559c-a922-8f9441bba0ef"
    );
    assert!(identity.matches_id(&identity.verification_id()));
    assert!(identity.matches_id("488ce0b6-907d-559c-a922-8f9441bba0ef"));
    assert!(!identity.matches_id(&"c".repeat(64)));
    let policy = VerificationPolicySnapshot::from_dict(&json!({
        "profile": "forge-external-db-v2", "scope": "branch", "checks": [["make", "ci"]],
    }))
    .unwrap();
    assert_eq!(
        policy.policy_sha256(),
        "a83dc91ba478e280fb3ab026219ac75d15b1325b9e7a6de5a527a7094beda03d"
    );
}

#[test]
fn manifest_conflicts_and_entry_rules() {
    // A file may not also be a directory prefix of another file.
    assert!(ArtifactManifest::new(vec![
        ArtifactEntry::new("src", "100644", 1, &"a".repeat(64)).unwrap(),
        ArtifactEntry::new("src/main.rs", "100644", 1, &"b".repeat(64)).unwrap(),
    ])
    .is_err());
    assert!(ArtifactEntry::new("../escape", "100644", 1, &"a".repeat(64)).is_err());
    assert!(ArtifactEntry::new("ok.rs", "100664", 1, &"a".repeat(64)).is_err());
    assert!(ArtifactEntry::new("ok.rs", "100644", -1, &"a".repeat(64)).is_err());
}
