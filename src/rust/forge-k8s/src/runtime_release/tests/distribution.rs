use super::*;
use forge_clients::fs::{FsService, MemoryFsClient};

fn sample_spec(version: &str, seq: u64, payload: &[u8]) -> ReleaseBundleSpec {
    let sha = sha256_bytes(payload);
    let mut smoke_manifest = BTreeMap::new();
    smoke_manifest.insert("bin/forge-pg-proxy".into(), sha.clone());
    smoke_manifest.insert("bin/forge-event-relay".into(), sha.clone());
    ReleaseBundleSpec {
        version: version.into(),
        promotion_seq: seq,
        commit: "a".repeat(40),
        smoke_manifest,
        artifacts: vec![
            ReleaseArtifact {
                role: RuntimeRoleKind::PgProxy,
                relative_path: "bin/forge-pg-proxy".into(),
                sha256: sha.clone(),
                bytes: payload.to_vec(),
            },
            ReleaseArtifact {
                role: RuntimeRoleKind::EventRelay,
                relative_path: "bin/forge-event-relay".into(),
                sha256: sha,
                bytes: payload.to_vec(),
            },
        ],
    }
}

#[test]
pub(crate) fn global_publisher_and_two_independent_consumers_settle_across_failures() {
    let fs = FsService::from_io(MemoryFsClient::new());
    let global = PathBuf::from("/pvc/global");
    let mut publisher = GlobalReleasePublisher::new(fs.clone(), global.clone(), 2);

    // Partial staging does not advertise
    let v1 = sample_spec("v1.0.0", 1, b"\x7fELF-v1");
    assert_eq!(
        publisher.publish_bundle(&v1, true, false).unwrap(),
        PublishOutcome::PartialNotAdvertised
    );
    assert!(!publisher.is_version_discoverable("v1.0.0"));

    // Interrupted before event reconciles to one event
    assert!(matches!(
        publisher.publish_bundle(&v1, false, true).unwrap(),
        PublishOutcome::AwaitingEventAnnouncement { .. }
    ));
    let PublishOutcome::Published(ev1) = publisher.reconcile_interrupted_publish("v1.0.0").unwrap()
    else {
        panic!("expected reconciled publish")
    };

    // Two independent consumers in separate namespaces
    let mut pg_consumer = RoleReleaseConsumer::new(
        fs.clone(),
        RuntimeRoleKind::PgProxy,
        "database",
        PathBuf::from("/pvc/pg-proxy"),
        global.clone(),
        2,
    );
    let mut relay_consumer = RoleReleaseConsumer::new(
        fs,
        RuntimeRoleKind::EventRelay,
        "cicd",
        PathBuf::from("/pvc/event-relay"),
        global,
        2,
    );
    assert!(pg_consumer
        .attempt_cross_claim_write(Path::new("/pvc/global/latest.txt"))
        .is_err());

    let deps = BTreeSet::new();
    assert!(matches!(
        pg_consumer
            .apply_release(&ev1, true, false, &deps, true, false)
            .unwrap(),
        ConsumerOutcome::Activated(_)
    ));
    assert!(matches!(
        relay_consumer
            .apply_release(&ev1, true, false, &deps, true, false)
            .unwrap(),
        ConsumerOutcome::Activated(_)
    ));

    // v2 succeeds for pg_proxy while relay fails verification -> relay keeps v1 on replay
    let v2 = sample_spec("v2.0.0", 2, b"\x7fELF-v2");
    let PublishOutcome::Published(ev2) = publisher.publish_bundle(&v2, false, false).unwrap()
    else {
        panic!("v2")
    };
    assert!(matches!(
        pg_consumer
            .apply_release(&ev2, true, false, &deps, true, false)
            .unwrap(),
        ConsumerOutcome::Activated(_)
    ));
    assert!(matches!(
        relay_consumer.apply_release(&ev2, true, true, &deps, true, false).unwrap(),
        ConsumerOutcome::PreservedHealthyRetryable { previous_version: Some(ref prev), .. } if prev == "v1.0.0"
    ));
    // Redelivery: pg_proxy stays idempotently on v2, relay finishes v2 when healthy
    assert_eq!(
        pg_consumer
            .apply_release(&ev2, true, false, &deps, true, false)
            .unwrap(),
        ConsumerOutcome::AlreadyActive("v2.0.0".into())
    );
    assert!(matches!(
        relay_consumer
            .apply_release(&ev2, true, false, &deps, true, false)
            .unwrap(),
        ConsumerOutcome::Activated(_)
    ));
}
