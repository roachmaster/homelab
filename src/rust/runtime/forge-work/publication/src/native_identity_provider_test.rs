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

struct OwnedArtifactSource;

impl NativeArtifactsPort for OwnedArtifactSource {
    fn acquire(
        &mut self,
        repository: &Path,
        _commit: &str,
    ) -> Result<ArtifactManifest, PublicationError> {
        let bytes = std::fs::read(repository.join("source.txt"))
            .map_err(|e| PublicationError::Code(e.to_string()))?;
        let entry = crate::publication::artifact_identity::ArtifactEntry::new(
            "source.txt",
            "100644",
            bytes.len() as i64,
            &format!("{:x}", Sha256::digest(&bytes)),
        )
        .map_err(PublicationError::Code)?;
        ArtifactManifest::new(vec![entry]).map_err(PublicationError::Code)
    }
}

struct IdentityFixture(PathBuf);
impl Drop for IdentityFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn frozen_identity_reloads_and_rejects_changed_inputs() {
    use std::os::unix::fs::MetadataExt;
    let fixture = IdentityFixture(std::env::temp_dir().join(format!(
            "forge-identity-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    std::fs::create_dir(&fixture.0).unwrap();
    let repository = fixture.0.join("repository");
    std::fs::create_dir(&repository).unwrap();
    std::fs::write(repository.join("source.txt"), b"original").unwrap();
    let config = NativeIdentityConfig::new(
        fixture.0.join("state"),
        PROTOCOL,
        Some("2026-01-01T00:00:00Z".into()),
    )
    .unwrap();
    let factory = NativeVerificationIdentityFactory {
        config,
        owner: std::fs::metadata(&fixture.0).unwrap().uid(),
    };
    let mut provider = factory.create(Box::new(OwnedArtifactSource));
    let job = json!({
        "review_id": "123e4567-e89b-42d3-a456-426614174000",
        "owner_id": "owner", "project_alias": "homelab", "task_id": "task",
        "attempt_id": "attempt", "workflow_id": "workflow", "correlation_id": "correlation",
        "hosted_deadline_at": "2026-01-03T00:00:00Z",
        "candidate_commit": "a".repeat(40), "integration_base": "b".repeat(40),
        "gate_manifest_sha256": "c".repeat(64)
    });
    let provenance = json!({
        "candidate_commit": job["candidate_commit"], "integration_base": job["integration_base"],
        "native_gate_manifest_sha256": job["gate_manifest_sha256"], "verifier_sha256": "d".repeat(64)
    });
    let plan = CiGatePlan {
        profile: "native".into(),
        scope: "branch".into(),
        checks: vec![],
        labels: vec![],
        logical_checks: vec![],
        phases: vec![],
    };
    let review = job["review_id"].as_str().unwrap();
    assert!(!provider.snapshot_exists(review));
    assert!(provider.selected(&job).unwrap());
    let snapshot = provider
        .freeze(
            &job,
            &repository,
            &job,
            &plan,
            &provenance,
            &|_| true,
            &|_| false,
        )
        .unwrap()
        .unwrap();
    let reference = NativeVerificationIdentityProvider::reference(&snapshot).unwrap();
    let mut reloaded = factory.create(Box::new(OwnedArtifactSource));
    assert!(reloaded.snapshot_exists(review));
    assert_eq!(reloaded.read(review).unwrap(), snapshot);
    assert_eq!(
        reloaded
            .acquire(&job, &repository, Some(&reference))
            .unwrap(),
        snapshot
    );
    assert_eq!(
        reloaded
            .freeze(
                &job,
                &repository,
                &job,
                &plan,
                &provenance,
                &|_| false,
                &|_| true
            )
            .unwrap(),
        Some(snapshot.clone())
    );
    for key in SCOPE {
        let mut changed = job.clone();
        changed[key] = json!("different");
        assert_eq!(
            reloaded
                .validate(&snapshot, &changed, &repository, None)
                .unwrap_err()
                .code(),
            "native_identity_scope_changed",
            "{key}"
        );
    }
    for key in [
        "candidate_commit",
        "integration_base",
        "gate_manifest_sha256",
    ] {
        let mut changed = job.clone();
        changed[key] = json!("different");
        assert_eq!(
            reloaded
                .validate(&snapshot, &changed, &repository, None)
                .unwrap_err()
                .code(),
            "native_identity_source_changed",
            "{key}"
        );
    }
    let mut changed_reference = reference.clone();
    changed_reference["policy_sha256"] = json!("0".repeat(64));
    assert_eq!(
        reloaded
            .acquire(&job, &repository, Some(&changed_reference))
            .unwrap_err()
            .code(),
        "native_identity_source_changed"
    );
    std::fs::write(repository.join("source.txt"), b"modified").unwrap();
    assert_eq!(
        reloaded
            .acquire(&job, &repository, Some(&reference))
            .unwrap_err()
            .code(),
        "native_identity_artifact_changed"
    );
    assert_eq!(reloaded.read(review).unwrap(), snapshot);
    let mut tampered = snapshot.clone();
    tampered["policy"]["policy"]["name"] = json!("different");
    std::fs::write(
        reloaded.path(review).unwrap(),
        crate::canonical::canonical_json(&tampered),
    )
    .unwrap();
    assert_eq!(
        reloaded.read(review).unwrap_err().code(),
        "native_identity_unavailable"
    );
}
