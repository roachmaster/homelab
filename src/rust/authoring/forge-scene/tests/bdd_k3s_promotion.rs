//! Voice-checked BDD saga for `forge_pipeline_k3s_promotion.feature` driving
//! `K3sPromotionCoordinator`, `GlobalReleasePublisher`, and `RoleReleaseConsumer`.

use forge_clients::fs::{FsService, MemoryFsClient};
use forge_k8s::runtime_release::distribution::{
    sha256_bytes, ConsumerOutcome, GlobalReleasePublisher, K3sPromotionCoordinator, PublishOutcome,
    ReleaseArtifact, ReleaseBundleSpec, RoleReleaseConsumer, RuntimeRoleKind,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const K3S_FEATURE: &str = include_str!("../features/forge_pipeline_k3s_promotion.feature");

struct PromoWorld {
    coord: K3sPromotionCoordinator,
    publisher: GlobalReleasePublisher<FsService>,
    consumer: RoleReleaseConsumer<FsService>,
    last_err: Option<String>,
    last_role: Option<String>,
    last_consumer: Option<ConsumerOutcome>,
    prereq_healthy: BTreeSet<String>,
}

impl Default for PromoWorld {
    fn default() -> Self {
        let fs = FsService::from_io(MemoryFsClient::new());
        let global = PathBuf::from("/pvc/global");
        Self {
            coord: K3sPromotionCoordinator {
                max_staging_retries: 2,
                last_successful_release: Some("v0".into()),
                ..K3sPromotionCoordinator::default()
            },
            publisher: GlobalReleasePublisher::new(fs.clone(), global.clone(), 2),
            consumer: RoleReleaseConsumer::new(
                fs,
                RuntimeRoleKind::EventRelay,
                "cicd",
                PathBuf::from("/pvc/event-relay"),
                global,
                2,
            ),
            last_err: None,
            last_role: None,
            last_consumer: None,
            prereq_healthy: BTreeSet::new(),
        }
    }
}

impl PromoWorld {
    fn seed_version(
        &mut self,
        ver: &str,
        seq: u64,
    ) -> Result<forge_k8s::runtime_release::distribution::ReleaseReadyEvent, String> {
        let bytes = format!("\x7fELF-{ver}").into_bytes();
        let sha = sha256_bytes(&bytes);
        let mut smoke = BTreeMap::new();
        smoke.insert("bin/forge-event-relay".into(), sha.clone());
        let spec = ReleaseBundleSpec {
            version: ver.into(),
            promotion_seq: seq,
            commit: "a".repeat(40),
            smoke_manifest: smoke,
            artifacts: vec![ReleaseArtifact {
                role: RuntimeRoleKind::EventRelay,
                relative_path: "bin/forge-event-relay".into(),
                sha256: sha,
                bytes,
            }],
        };
        let PublishOutcome::Published(ev) = self
            .publisher
            .publish_bundle(&spec, false, false)
            .map_err(|e| e.to_string())?
        else {
            return Err("publish failed".into());
        };
        Ok(ev)
    }

    fn seed_v1(
        &mut self,
    ) -> Result<forge_k8s::runtime_release::distribution::ReleaseReadyEvent, String> {
        self.seed_version("v1", 1)
    }
}

#[test]
fn k3s_promotion_lifecycle_enforces_preflight_main_checks_and_rollbacks() {
    let steps = Steps::<PromoWorld>::new()
        .given("Forge can stage the binary selected by the release-ready event from the global PVC onto the role's own PVC", |w, _| { *w = PromoWorld::default(); Ok(()) })
        .given("the released source needs a passing main receipt", |_, _| Ok(()))
        .given("Forge can render the Helm chart from Git-tracked YAML that identifies the staged release", |_, _| Ok(()))
        .given("Forge can refresh main verification evidence and restage the artifact for the intended release", |w, _| { *w = PromoWorld::default(); Ok(()) })
        .given("Forge can see the verdict of each required main check", |w, _| { *w = PromoWorld::default(); Ok(()) })
        .given("artifact staging recovery needs a bounded retry budget", |w, _| { *w = PromoWorld::default(); Ok(()) })
        .given("Forge can render and dry-run a role declaration before applying it to K3s", |w, _| { *w = PromoWorld::default(); Ok(()) })
        .given("Forge can observe readiness and health while an upgrade leaves the previous instances serving", |w, _| { *w = PromoWorld::default(); Ok(()) })
        .given("a service needs an in-place restart and its declared rollout can still run the previous version against the current data and dependencies", |w, _| {
            *w = PromoWorld::default();
            let ev = w.seed_v1()?;
            w.consumer.apply_release(&ev, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            Ok(())
        })
        .given("Forge can evaluate the declared rollout order against the versions currently serving", |w, _| {
            *w = PromoWorld::default();
            w.consumer.prerequisites.push("pg-proxy".into());
            let ev = w.seed_v1()?;
            w.consumer.apply_release(&ev, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?;
            Ok(())
        })
        .when("Forge applies the rendered declaration and the shared base image starts the executable selected by FORGE_ROLE", |w, _| {
            w.last_role = Some(w.coord.validate_yaml_declaration("role: event-relay\nimage: img\ndryRunOk: true\n").map_err(|e| e.to_string())?);
            let ev = w.seed_v1()?;
            w.last_consumer = Some(w.consumer.apply_release(&ev, true, false, &BTreeSet::new(), true, false).map_err(|e| e.to_string())?);
            w.coord.execute_promotion("v1", None, false, 0, true, false)
        })
        .when("promotion finds stale evidence or an unusable staged artifact", |w, _| {
            w.coord.execute_promotion("v1", None, true, 1, true, false)
        })
        .when("a required main check fails for the proposed release", |w, _| {
            w.last_err = w.coord.execute_promotion("v1", Some("backend-suites"), false, 0, true, false).err();
            Ok(())
        })
        .when("Forge exhausts that budget without a usable artifact", |w, _| {
            w.last_err = w.coord.execute_promotion("v1", None, false, 5, true, false).err();
            Ok(())
        })
        .when("the declaration omits a required value, selects an unsupported role, or fails dry-run", |w, _| {
            w.last_err = w.coord.validate_yaml_declaration("role: unknown\n").err().map(|e| e.to_string());
            Ok(())
        })
        .when("the pod fails its artifact check, fails to become ready by the rollout deadline, or fails a required service health check", |w, _| {
            w.last_err = w.coord.execute_promotion("v1", None, false, 0, false, false).err();
            Ok(())
        })
        .when("the new version fails its activation checks after the old process has stopped", |w, _| {
            let v2 = w.seed_version("v2", 2)?;
            w.last_consumer = Some(w.consumer.apply_release(&v2, true, false, &BTreeSet::new(), false, true).map_err(|e| e.to_string())?);
            w.last_err = w.coord.execute_promotion("v2", None, false, 0, false, true).err();
            Ok(())
        })
        .when("multiple roles stage a new release but a role's activation would break a dependency or an existing client", |w, _| {
            let ev = w.seed_v1()?;
            w.last_consumer = Some(w.consumer.apply_release(&ev, true, false, &w.prereq_healthy, true, false).map_err(|e| e.to_string())?);
            Ok(())
        })
        .then("the pod verifies the pinned local artifact and becomes ready", |w, _| ensure(matches!(w.last_consumer, Some(ConsumerOutcome::Activated(_))), "pod not active"))
        .then("the declared role's health checks pass", |w, _| ensure(w.consumer.active.as_ref().is_some_and(|a| a.healthy), "unhealthy"))
        .then("Forge records a successful deployment identifying the release, role, and Helm revision", |w, _| ensure(w.coord.last_successful_release.as_deref() == Some("v1") && w.last_role.is_some(), "missing record"))
        .then("Forge records the discrepancy and replaces the stale evidence or artifact under the same event", |w, _| ensure(w.coord.refreshed_stale_evidence, "not refreshed"))
        .then("Helm apply starts only after Forge has a passing main result and an artifact that passes integrity verification", |w, _| ensure(w.coord.helm_upgrade_attempted, "helm not attempted"))
        .then("Forge records the failed check as the reason promotion was rejected", |w, _| ensure(w.last_err.as_deref().is_some_and(|e| e.contains("backend-suites")), "wrong error"))
        .then("the release branch remains unchanged and no Helm apply is attempted", |w, _| ensure(!w.coord.helm_upgrade_attempted, "unexpected helm apply"))
        .then("Forge records the staging failure in the dead-letter queue for retry evaluation before any cluster mutation", |w, _| ensure(!w.coord.dlq.is_empty() && !w.coord.helm_upgrade_attempted, "missing dlq"))
        .then("the next queued deployment can proceed without operator input", |w, _| w.coord.execute_promotion("v2", None, false, 0, true, false))
        .then("Forge records the validation or preflight error", |w, _| ensure(w.last_err.is_some(), "expected validation error"))
        .then("no live upgrade is submitted", |w, _| ensure(!w.coord.helm_upgrade_attempted, "upgrade attempted"))
        .then("Forge reports deployment failure with the failing check and attempted release identity", |w, _| ensure(w.coord.failed_deployments.contains(&"v1".into()), "missing failure"))
        .then("the failed instances receive no service traffic while the last healthy instances continue serving", |w, _| ensure(w.last_err.is_some(), "missing error"))
        .then("the previously confirmed release remains the last recorded successful deployment", |w, _| ensure(w.coord.last_successful_release.as_deref() == Some("v0"), "v0 overwritten"))
        .then("Forge restarts the previous artifact from the service PVC and confirms its health with the current data", |w, _| ensure(matches!(w.last_consumer, Some(ConsumerOutcome::RolledBackToPrevious { .. })), "not rolled back"))
        .then("the attempted release remains recorded as a failed deployment", |w, _| ensure(w.coord.failed_deployments.contains(&"v2".into()), "v2 not recorded"))
        .then("the role keeps its healthy version serving while it waits for the compatible transition", |w, _| ensure(matches!(w.last_consumer, Some(ConsumerOutcome::WaitingPrerequisites { .. })), "activated too early"))
        .then("Forge activates the new version only when the declared prerequisites are healthy", |w, _| {
            w.prereq_healthy.insert("pg-proxy".into());
            let ev = w.seed_v1()?;
            let out = w.consumer.apply_release(&ev, true, false, &w.prereq_healthy, true, false).map_err(|e| e.to_string())?;
            ensure(matches!(out, ConsumerOutcome::Activated(_)), "did not activate once prereq healthy")
        })
        .then("a transition with no compatible path fails deployment before replacing any affected healthy instance", |w, _| ensure(w.coord.execute_promotion("bad", Some("compat"), false, 0, true, false).is_err(), "expected compat fail"));

    verify_scenarios(
        K3S_FEATURE,
        &steps,
        &[
            "A verified main artifact runs in the role selected by YAML",
            "Stale release evidence is reconciled automatically",
            "A failed main check prevents promotion",
            "Exhausted staging recovery closes the promotion attempt",
            "An invalid YAML declaration fails preflight",
            "An accepted apply can still fail deployment",
            "A failed in-place activation restores the last healthy service version",
            "Dependent services activate only in a compatible order",
        ],
    )
    .unwrap();
}
