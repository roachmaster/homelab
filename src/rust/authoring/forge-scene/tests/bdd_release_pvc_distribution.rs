//! Voice-checked BDD saga driving `GlobalReleasePublisher` and multiple independent
//! `RoleReleaseConsumer` instances over `MemoryFsClient`.

use forge_clients::fs::{FsService, MemoryFsClient};
use forge_k8s::runtime_release::distribution::{
    sha256_bytes, ConsumerOutcome, GlobalReleasePublisher, PublishOutcome, ReleaseArtifact,
    ReleaseBundleSpec, ReleaseReadyEvent, RoleReleaseConsumer, RuntimeRoleKind,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const DIST_FEATURE: &str = include_str!("../features/forge_pipeline_artifact_distribution.feature");
const EDGE_CI_FEATURE: &str = include_str!("../features/forge_edge_ci_release_pvc.feature");
const EDGE_SVC_FEATURE: &str =
    include_str!("../features/forge_edge_release_pvc_microservices.feature");

struct DistWorld {
    publisher: GlobalReleasePublisher<FsService>,
    pg_consumer: RoleReleaseConsumer<FsService>,
    relay_consumer: RoleReleaseConsumer<FsService>,
    v1_spec: ReleaseBundleSpec,
    v2_spec: ReleaseBundleSpec,
    v1_event: Option<ReleaseReadyEvent>,
    v2_event: Option<ReleaseReadyEvent>,
    last_publish: Option<PublishOutcome>,
    last_pg: Option<ConsumerOutcome>,
    last_relay: Option<ConsumerOutcome>,
    cross_write_refused: bool,
    discovered: Option<String>,
}

fn spec(ver: &str, seq: u64, bytes_a: &[u8], expected_a: &[u8]) -> ReleaseBundleSpec {
    let exp_sha = sha256_bytes(expected_a);
    let mut smoke = BTreeMap::new();
    smoke.insert("bin/forge-pg-proxy".into(), exp_sha.clone());
    smoke.insert("bin/forge-event-relay".into(), exp_sha.clone());
    ReleaseBundleSpec {
        version: ver.into(),
        promotion_seq: seq,
        commit: "a".repeat(40),
        smoke_manifest: smoke,
        artifacts: vec![
            ReleaseArtifact {
                role: RuntimeRoleKind::PgProxy,
                relative_path: "bin/forge-pg-proxy".into(),
                sha256: exp_sha.clone(),
                bytes: bytes_a.to_vec(),
            },
            ReleaseArtifact {
                role: RuntimeRoleKind::EventRelay,
                relative_path: "bin/forge-event-relay".into(),
                sha256: exp_sha,
                bytes: bytes_a.to_vec(),
            },
        ],
    }
}

impl Default for DistWorld {
    fn default() -> Self {
        let fs = FsService::from_io(MemoryFsClient::new());
        let global = PathBuf::from("/pvc/global");
        Self {
            publisher: GlobalReleasePublisher::new(fs.clone(), global.clone(), 2),
            pg_consumer: RoleReleaseConsumer::new(
                fs.clone(),
                RuntimeRoleKind::PgProxy,
                "database",
                PathBuf::from("/pvc/pg-proxy"),
                global.clone(),
                2,
            ),
            relay_consumer: RoleReleaseConsumer::new(
                fs,
                RuntimeRoleKind::EventRelay,
                "cicd",
                PathBuf::from("/pvc/event-relay"),
                global,
                2,
            ),
            v1_spec: spec("v1", 1, b"\x7fELF-v1", b"\x7fELF-v1"),
            v2_spec: spec("v2", 2, b"\x7fELF-v2", b"\x7fELF-v2"),
            v1_event: None,
            v2_event: None,
            last_publish: None,
            last_pg: None,
            last_relay: None,
            cross_write_refused: false,
            discovered: None,
        }
    }
}

impl DistWorld {
    fn publish_v1(&mut self) -> Result<(), String> {
        let out = self
            .publisher
            .publish_bundle(&self.v1_spec, false, false)
            .map_err(|e| e.to_string())?;
        if let PublishOutcome::Published(ev) = &out {
            self.v1_event = Some(ev.clone());
        }
        self.last_publish = Some(out);
        Ok(())
    }
    fn publish_v2(&mut self) -> Result<(), String> {
        let out = self
            .publisher
            .publish_bundle(&self.v2_spec, false, false)
            .map_err(|e| e.to_string())?;
        if let PublishOutcome::Published(ev) = &out {
            self.v2_event = Some(ev.clone());
        }
        self.last_publish = Some(out);
        Ok(())
    }
}

#[test]
fn global_pvc_distribution_and_edge_contracts_hold_across_independent_consumers() {
    let steps = Steps::<DistWorld>::new()
        .given("Forge can reproduce the smoke-tested bundle from the promoted source and recorded build inputs", |w, _| { *w = DistWorld::default(); Ok(()) })
        .given("Forge can compare the release build output with the manifest retained by main verification", |w, _| w.publish_v1())
        .given("Forge can reconcile a release publication with the bundle and its durable event record", |w, _| { *w = DistWorld::default(); Ok(()) })
        .given("the shared base image can select the service role and read the global release PVC", |w, _| w.publish_v1())
        .given("Forge can order complete bundles by their release branch promotions", |w, _| w.publish_v2())
        .given("Forge can track the staged and active versions of a service", |w, _| {
            w.publish_v1()?;
            w.publish_v2()?;
            let ev2 = w.v2_event.clone().unwrap();
            w.pg_consumer.apply_release(&ev2, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            Ok(())
        })
        .given("Forge can record which release is ready for each declared service role", |w, _| w.publish_v1())
        .given("the service can stage a new release separately from its current version", |w, _| {
            w.publish_v1()?;
            let ev1 = w.v1_event.clone().unwrap();
            w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            w.relay_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            Ok(())
        })
        .given("Forge can inspect the manifest and artifacts that were durably staged on the global claim", |w, _| {
            let out = w.publisher.publish_bundle(&w.v1_spec, false, true).map_err(|e| e.to_string())?;
            ensure(matches!(out, PublishOutcome::AwaitingEventAnnouncement { .. }), "expected unannounced bundle")
        })
        .given("Forge can grant each service identity the storage access required for its declared role", |w, _| w.publish_v1())
        .given("a service can start from its last verified local artifact while the shared release is unavailable", |w, _| {
            w.publish_v1()?;
            let ev1 = w.v1_event.clone().unwrap();
            w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            w.publish_v2()
        })
        .given("Forge can promote one passing main candidate and publish one complete global bundle", |w, _| {
            w.publish_v1()?;
            let ev1 = w.v1_event.clone().unwrap();
            w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            w.relay_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            w.publish_v2()
        })
        .given("two services can independently resume delivery of that release from JetStream", |_, _| Ok(()))
        .when("the release branch update is confirmed", |w, _| w.publish_v1())
        .when("the rebuilt bundle contains different executable or asset content", |w, _| {
            let bad = spec("v2", 2, b"\x7fELF-altered", b"\x7fELF-v2");
            w.last_publish = Some(w.publisher.publish_bundle(&bad, false, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("the publisher stops before the bundle is complete or after publishing it but before recording the event", |w, _| {
            w.last_publish = Some(w.publisher.publish_bundle(&w.v1_spec, true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("the service receives the release-ready event for that role", |w, _| {
            let ev = w.v1_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("the build for an earlier promotion finishes after a later release is ready", |w, _| {
            w.last_publish = Some(w.publisher.publish_bundle(&w.v1_spec, false, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("a delayed rollout is ready to activate after the service has already activated a newer release", |w, _| {
            let ev1 = w.v1_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("a new or returning pod starts after a release-ready event was sent", |w, _| {
            w.discovered = w.pg_consumer.discover_ready_version();
            let ev1 = w.v1_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("the shared artifact is temporarily unavailable or the local copy fails verification", |w, _| {
            w.publish_v2()?;
            let ev2 = w.v2_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev2, true, true, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            w.last_relay = Some(w.relay_consumer.apply_release(&ev2, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("the publisher stops after making the bundle readable but before recording the ready event", |w, _| {
            w.last_publish = Some(w.publisher.reconcile_interrupted_publish("v1").map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("services in different namespaces stage the same release", |w, _| {
            let ev1 = w.v1_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            w.last_relay = Some(w.relay_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            w.cross_write_refused = w.pg_consumer.attempt_cross_claim_write(Path::new("/pvc/global/latest.txt")).is_err()
                && w.pg_consumer.attempt_cross_claim_write(Path::new("/pvc/event-relay/bin")).is_err();
            Ok(())
        })
        .when("the service receives a newer release announcement and the global claim cannot be read", |w, _| {
            let ev2 = w.v2_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev2, false, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("the first service verifies its copy and becomes healthy while the second service's copy fails", |w, _| {
            let ev2 = w.v2_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev2, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            w.last_relay = Some(w.relay_consumer.apply_release(&ev2, true, true, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("JetStream later redelivers the same release to both consumers", |w, _| {
            let ev2 = w.v2_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev2, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            w.last_relay = Some(w.relay_consumer.apply_release(&ev2, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .then("Forge confirms the rebuilt binaries and companion assets match the smoke-tested bundle", |w, _| ensure(matches!(w.last_publish, Some(PublishOutcome::Published(_))), "not published"))
        .then("Forge publishes the complete bundle and its manifest in a versioned location on the global release PVC", |w, _| ensure(w.publisher.is_version_discoverable("v1"), "not discoverable"))
        .then("Forge records the published version and emits a durable release-ready event only after the bundle can be read", |w, _| ensure(w.publisher.emitted_events().len() == 1, "expected 1 event"))
        .then("the event identifies the release version and the artifacts available to each role", |w, _| ensure(w.v1_event.as_ref().is_some_and(|e| e.roles.len() >= 2), "expected role map"))
        .then("Forge records the differing artifacts and retries publication under the same release event", |w, _| ensure(matches!(w.last_publish, Some(PublishOutcome::RetryRecorded { ref differing_artifacts, .. }) if !differing_artifacts.is_empty()), "expected retry"))
        .then("the mismatched bundle is never advertised as ready", |w, _| ensure(!w.publisher.is_version_discoverable("v2"), "mismatched v2 leaked"))
        .then("exhausted retries dead-letter the publication while the last ready bundle remains available", |w, _| {
            let bad = spec("v2", 2, b"\x7fELF-altered", b"\x7fELF-v2");
            let out = w.publisher.publish_bundle(&bad, false, false).map_err(|e| e.to_string())?;
            ensure(matches!(out, PublishOutcome::DeadLettered { .. }) && w.publisher.latest_version() == Some("v1"), "expected DLQ and v1")
        })
        .then("incomplete files remain unavailable to consumers", |w, _| ensure(!w.publisher.is_version_discoverable("v1"), "incomplete visible"))
        .then("recovery resumes publication or emits the missing event for the completed bundle", |w, _| {
            let _ = w.publisher.publish_bundle(&w.v1_spec, false, true).map_err(|e| e.to_string())?;
            let out = w.publisher.reconcile_interrupted_publish("v1").map_err(|e| e.to_string())?;
            ensure(matches!(out, PublishOutcome::Published(_)), "recovery failed")
        })
        .then("versions offered for rollout have one logical release-ready event each", |w, _| ensure(w.publisher.emitted_events().len() == 1, "duplicate event"))
        .then("the service copies the declared bundle into a versioned location on its own PVC and verifies it against the artifact manifest", |w, _| ensure(matches!(w.last_pg, Some(ConsumerOutcome::Activated(_))), "not activated"))
        .then("the service activates the local copy only after staging succeeds", |w, _| ensure(w.pg_consumer.active.as_ref().is_some_and(|a| a.version == "v1"), "wrong active"))
        .then("the service reports its running version after readiness and service health checks pass", |w, _| ensure(w.pg_consumer.active.as_ref().is_some_and(|a| a.healthy), "not healthy"))
        .then("Forge retains the earlier build result for inspection and leaves discovery on the later bundle", |w, _| ensure(matches!(w.last_publish, Some(PublishOutcome::LateBuildRetained { .. })) && w.publisher.latest_version() == Some("v2"), "late build moved discovery"))
        .then("the late publication creates no rollout to the older version", |w, _| ensure(!w.publisher.emitted_events().iter().any(|e| e.version == "v1"), "late rollout emitted"))
        .then("Forge settles the older rollout as superseded and keeps the newer version active", |w, _| ensure(matches!(w.last_pg, Some(ConsumerOutcome::Superseded { .. })) && w.pg_consumer.active.as_ref().is_some_and(|a| a.version == "v2"), "not superseded"))
        .then("the pod discovers the current published version for its role and stages it if needed", |w, _| ensure(w.discovered.as_deref() == Some("v1"), "not discovered"))
        .then("duplicate or older release events do not cause a second rollout or replace a newer running version", |w, _| {
            let ev1 = w.v1_event.clone().unwrap();
            let dup = w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            ensure(dup == ConsumerOutcome::AlreadyActive("v1".into()) && w.pg_consumer.activations.len() == 1, "duplicate rollout")
        })
        .then("Forge records the failed staging attempt and the last healthy local version stays available", |w, _| ensure(!w.pg_consumer.retry_failures.is_empty() && w.pg_consumer.active.as_ref().is_some_and(|a| a.version == "v1"), "lost healthy v1"))
        .then("retry or dead-letter handling applies to that service's rollout without preventing other services from staging their copies", |w, _| ensure(matches!(w.last_relay, Some(ConsumerOutcome::Activated(_))), "relay blocked"))
        .then("a replacement validates the complete bundle and records one pending release announcement", |w, _| ensure(matches!(w.last_publish, Some(PublishOutcome::Published(_))) && w.publisher.emitted_events().len() == 1, "bad reconcile"))
        .then("an incomplete or modified bundle cannot be advertised as ready", |w, _| ensure(w.publisher.latest_version() == Some("v1"), "unexpected latest"))
        .then("each service can read the published bundle and write its own staged artifacts", |w, _| ensure(w.pg_consumer.active.is_some() && w.relay_consumer.active.is_some(), "missing consumer"))
        .then("attempts to overwrite the shared bundle or another service's claim are refused", |w, _| ensure(w.cross_write_refused, "cross write allowed"))
        .then("the service keeps its previous artifact serving and records a retryable staging failure", |w, _| ensure(matches!(w.last_pg, Some(ConsumerOutcome::PreservedHealthyRetryable { previous_version: Some(ref p), .. }) if p == "v1"), "did not preserve"))
        .then("recovery uses the current ready release before attempting another activation", |w, _| ensure(w.pg_consumer.discover_ready_version() == Some("v2".into()), "wrong discovery"))
        .then("the first service keeps its new version active and reports one successful activation", |w, _| ensure(matches!(w.last_pg, Some(ConsumerOutcome::AlreadyActive(ref v)) if v == "v2") && w.pg_consumer.activations.iter().filter(|v| *v == "v2").count() == 1, "pg rolled back"))
        .then("the second service still serves its previous version until its own verified staging and readiness succeed", |w, _| ensure(w.relay_consumer.active.as_ref().is_some_and(|a| a.version == "v2"), "relay did not recover"))
        .then("the retried delivery reuses the published bundle and never rolls back the healthy service", |w, _| ensure(w.pg_consumer.active.as_ref().is_some_and(|a| a.version == "v2"), "healthy rolled back"));

    let dist_names = [
        "A release branch update builds and publishes a complete release",
        "A build that differs from the smoke-tested bundle stays out of distribution",
        "An interrupted publish does not advertise partial files",
        "A microservice copies its role's artifacts onto its own PVC",
        "A late build cannot move the ready version backward",
        "An older staged bundle cannot replace a newer active version",
        "A service can discover the latest ready version after reconnecting",
        "A failed local copy leaves the last healthy version available",
        "A completed bundle survives a publisher interruption before announcement",
        "Across namespaces a service reads published bytes and writes only its own claim",
        "An unavailable global claim does not interrupt serving",
        "Two services settle a shared release independently across replay",
    ];
    verify_scenarios(DIST_FEATURE, &steps, &dist_names).unwrap();

    // Edge features: CI -> PVC and PVC -> microservices
    let edge_steps = Steps::<DistWorld>::new()
        .given("Forge CI can build a release from the promoted passing main delta", |w, _| { *w = DistWorld::default(); Ok(()) })
        .given("Forge CI can stage a release separately from published bundles", |w, _| w.publish_v1())
        .given("a service can select its artifact by release version and role", |w, _| w.publish_v1())
        .given("a service can stage a new artifact separately from the current version", |w, _| {
            w.publish_v1()?;
            let ev1 = w.v1_event.clone().unwrap();
            w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            Ok(())
        })
        .when("the release branch advances and the release build succeeds", |w, _| w.publish_v1())
        .when("the build fails or publishing stops before the bundle is complete", |w, _| {
            w.last_publish = Some(w.publisher.publish_bundle(&w.v2_spec, true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("the service receives the release-ready event for a newer published version", |w, _| {
            let ev1 = w.v1_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev1, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .when("copying or verifying the requested artifact fails", |w, _| {
            w.publish_v2()?;
            let ev2 = w.v2_event.clone().unwrap();
            w.last_pg = Some(w.pg_consumer.apply_release(&ev2, true, true, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .then("the shared PVC exposes the complete versioned bundle and its verified manifest", |w, _| ensure(w.publisher.is_version_discoverable("v1"), "missing bundle"))
        .then("the attempted version is unavailable for staging and the last ready release remains available", |w, _| ensure(!w.publisher.is_version_discoverable("v2") && w.publisher.latest_version() == Some("v1"), "v2 leaked"))
        .then("the service verifies the local copy, activates it from its own PVC, and reports readiness", |w, _| ensure(w.pg_consumer.active.as_ref().is_some_and(|a| a.healthy), "not healthy"))
        .then("the service reports the staging failure to Forge for retry and keeps serving its last healthy version", |w, _| ensure(matches!(w.last_pg, Some(ConsumerOutcome::PreservedHealthyRetryable { previous_version: Some(ref p), .. }) if p == "v1"), "lost v1"));

    verify_scenarios(
        EDGE_CI_FEATURE,
        &edge_steps,
        &[
            "A confirmed release advance produces a complete published bundle",
            "A partial upload is ineligible for service staging",
        ],
    )
    .unwrap();
    verify_scenarios(
        EDGE_SVC_FEATURE,
        &edge_steps,
        &[
            "A service activates the verified artifact for its declared role",
            "A failed copy preserves the running release and enters retry",
        ],
    )
    .unwrap();
}

#[cfg(unix)]
#[path = "release_pvc_publisher/pvc.rs"]
mod pvc_publisher;

#[cfg(unix)]
#[path = "release_pvc_stager/stager.rs"]
mod pvc_stager;

#[path = "release_pvc_orchestrator/orchestrator.rs"]
mod pvc_orchestrator;
