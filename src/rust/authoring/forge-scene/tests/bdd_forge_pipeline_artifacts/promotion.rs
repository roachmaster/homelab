//! Follow the registered CLI clients and Bridge into release and activation decisions.

use super::fixtures::{completed_job, BINARY, MAIN};
use super::{smoke_receipt, ARTIFACT, SMOKE_RECEIPT};
use forge_ci_common::native_policy::{
    native_coverage, native_gate_contract, native_phases_for_scope,
};
use forge_clients::{
    boot::{FsCoreMode, ProcessCoreMode},
    fs::{FsService, MemoryFsClient},
    process::{boot::memory::MemoryProcessClient, ProcessOps, ProcessService},
    register as register_clients, FacadeConfig,
};
use forge_core::{
    bootstrap::Registry,
    ingress::{Envelope, Header, RouteKey},
    provider::Factory,
};
use forge_k8s::{
    assembly::register as register_k8s,
    bridge::{CONTRACT_VERSION, ROUTE_RUNTIME_RELEASE_PROMOTE},
    build_bridge,
    runtime_release::{
        promotion::{Promotion, PromotionReport},
        Input, RuntimeRole,
    },
    K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sConfig, K8sPayload, K8sResponse,
    MemoryHttpProbeClient,
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::canonical::sha256_hex;
use serde_json::json;
use std::{path::Path, sync::Arc};

#[path = "../../../../tests/support/runtime_artifact_pod.rs"]
mod observation;

const ACTION: &str = "1a000000-0000-4000-8000-000000000001";
const CLAIM_UID: &str = "2a000000-0000-4000-8000-000000000001";
const CLAIM: &str = "forge-pg-proxy-artifacts";
const OLD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[derive(Default)]
struct World {
    fs: MemoryFsClient,
    proc: MemoryProcessClient,
    result: Option<Result<PromotionReport, String>>,
}

impl World {
    fn receipt(&self, pass: bool) {
        self.receipt_with_tree(pass, json!("c".repeat(40)));
    }

    fn receipt_with_tree(&self, pass: bool, tree: serde_json::Value) {
        let checks: Vec<_> = native_phases_for_scope("main").unwrap().into_iter().enumerate()
            .map(|(index, phase)| json!({"index":index,"argv":phase.argv,"returncode": u8::from(!pass && index == 0)}))
            .collect();
        let mut receipt = json!({
            "version": 4,
            "action_id": ACTION,
            "branch_scope": "main",
            "candidate_commit": MAIN,
            "expected_main": MAIN,
            "candidate_tree": tree,
            "request_sha256": "f".repeat(64),
            "verification_profile": "forge-sdlc-jenkins-v4",
            "gate_manifest_sha256": native_gate_contract("main").unwrap(),
            "status": if pass {"passed"} else {"failed"},
            "failure": if pass {None} else {Some("checks_failed")},
            "cleanup_confirmed": true,
            "coverage": native_coverage("main").unwrap(),
            "checks": checks,
        });
        if pass {
            let phases = forge_ci_common::native_policy::native_stage_evidence(
                "main",
                &receipt["checks"],
                None,
            )
            .unwrap();
            receipt
                .as_object_mut()
                .unwrap()
                .extend(phases.as_object().unwrap().clone());
        }
        self.fs.seed_root_owned_file(
            format!("/var/lib/forge-provisioning/delivery-ci-results/{ACTION}.json"),
            serde_json::to_vec(&receipt).unwrap(),
        );
    }

    fn prepare(&self, uid: &str) {
        self.receipt(true);
        self.fs.seed_file(ARTIFACT, BINARY);
        self.fs
            .seed_root_owned_file(SMOKE_RECEIPT, smoke_receipt(sha256_hex(BINARY)));
        self.proc.push_exit(0, b"mission-control", vec![]);
        self.proc
            .push_exit(0, format!("{MAIN}\trefs/heads/main\n"), vec![]);
        self.proc
            .push_exit(0, completed_job(RuntimeRole::PgProxy), vec![]);
        self.claim(uid);
    }

    fn claim(&self, uid: &str) {
        self.proc.push_exit(
            0,
            json!({
                "metadata":{"namespace":"database","name": CLAIM,"uid": uid},
                "status":{"phase":"Bound"}
            })
            .to_string()
            .into_bytes(),
            vec![],
        );
    }

    fn head(&self, commit: &str) {
        self.proc.push_exit(
            0,
            format!("{commit}\trefs/heads/release\n").into_bytes(),
            vec![],
        );
    }

    fn invoke(&mut self) -> Result<(), String> {
        self.invoke_role(RuntimeRole::PgProxy, ARTIFACT)
    }

    fn invoke_role(&mut self, role: RuntimeRole, artifact: &str) -> Result<(), String> {
        self.fs
            .seed_root_owned_file("/fixture/k3s.yaml", b"fixture");
        let mut config = K8sConfig::default();
        config.k3s.kubeconfig_path = Some("/fixture/k3s.yaml".into());
        config.helm.kubeconfig_path = config.k3s.kubeconfig_path.clone();
        config.helm.chart_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../src/resources/deploy/k8s/charts")
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let clients = register_clients(
            FacadeConfig::default()
                .with_process(ProcessCoreMode::memory(self.proc.clone()))
                .with_fs(FsCoreMode::Memory(self.fs.clone())),
        )
        .map_err(|e| e.to_string())?;
        let frozen = Registry::new()
            .register(clients)
            .map_err(|e| e.reason().to_string())?
            .register(register_k8s(config.clone()).map_err(|e| e.to_string())?)
            .map_err(|e| e.reason().to_string())?
            .freeze()
            .map_err(|e| e.reason().to_string())?;
        let (((), clients), k8s) = frozen.into_factories();
        let facade = clients.create().map_err(|e| e.to_string())?;
        let process: Arc<dyn ProcessOps> = Arc::new(ProcessService::new(
            facade.process().map_err(|e| e.to_string())?.raw().clone(),
        ));
        let context = K8sBridgeContext {
            caller: K8sCallerContext {
                allow_mutation: true,
                ..K8sCallerContext::read_only()
            },
            state: K8sBridgeState::new(
                config.clone(),
                k8s.k3s
                    .bind(process.clone())
                    .create()
                    .map_err(|e| e.to_string())?,
                k8s.helm.bind(process).create().map_err(|e| e.to_string())?,
                MemoryHttpProbeClient::new(),
                Arc::new(FsService::from_io(self.fs.clone())),
            ),
        };
        let bridge = build_bridge(&config).map_err(|error| format!("{error:?}"))?;
        let header = Header::new(
            RouteKey::new(ROUTE_RUNTIME_RELEASE_PROMOTE, CONTRACT_VERSION).unwrap(),
            "promotion-bdd",
        )
        .unwrap();
        let input = Promotion {
            artifact: Input {
                role,
                artifact: artifact.into(),
                commit: MAIN.into(),
                sha256: sha256_hex(BINARY),
            },
            main_action: ACTION.into(),
            claim_uid: CLAIM_UID.into(),
            values: "/fixture/role.yaml".into(),
        };
        self.result = Some(
            bridge
                .dispatch(
                    Envelope::new(header, K8sPayload::RuntimeReleasePromote(input)),
                    &context,
                )
                .map_err(|e| e.to_string())
                .and_then(|response| match response.payload {
                    K8sResponse::RuntimeReleasePromotion(report) => Ok(report),
                    _ => Err("unexpected promotion response".into()),
                }),
        );
        Ok(())
    }

    fn rejected(&self, expected: &str) -> Result<(), String> {
        ensure(
            matches!(&self.result, Some(Err(error)) if error.contains(expected)),
            format!("expected {expected:?}, got {:?}", self.result),
        )
    }

    fn workload(&self, ready: u64) {
        self.workload_readback(ready, false);
    }

    fn workload_readback(&self, ready: u64, replace_probe: bool) {
        let mut readback = json!({"items":[{
            "metadata":{"name":"forge-pg-proxy","namespace":"database","generation":2,"annotations":{"meta.helm.sh/release-name":"forge-pg-proxy","meta.helm.sh/release-namespace":"database"}},
            "spec":{"template":{"metadata":{"annotations":{
                "forge.thedevex.com/release-commit":MAIN,
                "forge.thedevex.com/release-sha256":sha256_hex(BINARY),
                "forge.thedevex.com/release-claim-uid":CLAIM_UID
            }},
            "spec":observation::pod(
                "pg-proxy",
                "forge-pg-proxy",
                "forge-pg-proxy",
                CLAIM,
                MAIN,
                &super::planner::image(),
            )}},
            "status":{"observedGeneration":2,"replicas":1,"updatedReplicas":1,"availableReplicas":1,"readyReplicas":1}
        }]});
        readback["items"][0]["status"]["readyReplicas"] = ready.into();
        if replace_probe {
            readback["items"][0]["spec"]["template"]["spec"]["containers"][0]["readinessProbe"] =
                json!({"exec":{"command":["/usr/bin/true"]}});
        }
        self.proc
            .push_exit(0, readback.to_string().into_bytes(), vec![]);
    }

    fn confirm_status(&self, revision: &str) {
        self.status_with_checksum(revision, &sha256_hex(BINARY));
    }
    fn status_with_checksum(&self, revision: &str, digest: &str) {
        self.proc.push_exit(0,json!({"version":7,"info":{"status":"deployed"},"name":"forge-pg-proxy","namespace":"database",
            "config":{"image":super::planner::image(),"role":"pg-proxy",
            "release":{"sourceRef":"refs/heads/main","commit":revision,"sha256":sha256_hex(BINARY),"claim":CLAIM,"claimUid":CLAIM_UID}}}).to_string().into_bytes(), vec![]);
        self.proc.push_exit(0,json!({"metadata":{"name":"forge-pg-proxy","namespace":"database",
            "annotations":{"meta.helm.sh/release-name":"forge-pg-proxy","meta.helm.sh/release-namespace":"database"}},
            "data":{"checksum":format!("{digest}  /opt/forge/runtime/pg-proxy")}}).to_string().into_bytes(),vec![]);
        self.claim(CLAIM_UID);
        self.head(MAIN);
    }
    fn push_count(&self) -> usize {
        self.proc
            .recorded_requests()
            .iter()
            .filter(|request| request.argv.last() == Some(&format!("{MAIN}:refs/heads/release")))
            .count()
    }

    fn activation_count(&self) -> usize {
        self.proc
            .recorded_requests()
            .iter()
            .filter(|request| {
                request.argv.iter().any(|arg| arg == "upgrade")
                    && !request.argv.iter().any(|arg| arg.starts_with("--dry-run"))
            })
            .count()
    }

    fn no_mutation(&self) -> Result<(), String> {
        ensure(
            self.proc.recorded_requests().iter().all(|request| {
                !request.argv.iter().any(|arg| arg == "push")
                    && (!request.argv.iter().any(|arg| arg == "upgrade")
                        || request.argv.iter().any(|arg| arg.starts_with("--dry-run")))
            }),
            "a rejected promotion reached Git push or live Helm",
        )
    }
}

#[test]
fn release_promotion_enters_through_registered_bridge() {
    let steps = Steps::<World>::new()
        .given("Forge can verify main and observe the intended bound role claim", |world, _| {
            world.prepare(CLAIM_UID);
            world.proc.push_exit(0, vec![], vec![]); // missing release ref
            world.proc.push_exit(0, vec![], vec![]); // Helm dry-run
            world.proc.push_exit(0, vec![], vec![]); // Git push
            world.head(MAIN);
            world.proc.push_exit(0, vec![], vec![]); // mandatory Helm preflight
            world.head(MAIN);
            world.claim(CLAIM_UID);
            world.proc.push_exit(0, br#"{"manifest":""}"#, vec![]); // inspect upgrade strategy
            world.proc.push_exit(0, b"deployed", vec![]);
            world.workload(1);
            world.confirm_status(MAIN);
            Ok(())
        })
        .given("the protected receipt can record a failed required check", |world, _| { world.receipt(false); Ok(()) })
        .given("Forge can observe a role claim with a different UID", |world, _| { world.prepare(ACTION); Ok(()) })
        .given("the declared role can fail Helm preflight after release admission", |world, _| {
            world.prepare(CLAIM_UID);
            world.proc.push_exit(0, vec![], vec![]);
            world.proc.push_exit(1, vec![], b"preflight refused");
            Ok(())
        })
        .given("the existing release history can diverge from tested main", |world, _| {
            world.prepare(CLAIM_UID);
            world.head(OLD);
            world.proc.push_exit(1, vec![], vec![]);
            Ok(())
        })
        .given("Forge can observe the exact promoted revision already healthy on the assigned claim", |world, _| {
            world.prepare(CLAIM_UID);
            world.head(MAIN);
            world.workload(1);
            world.confirm_status(MAIN);
            Ok(())
        })
        .given("Forge can observe the intended ref after an interrupted Git push", |world, _| {
            world.prepare(CLAIM_UID);
            world.proc.push_exit(0, vec![], vec![]);
            world.proc.push_exit(0, vec![], vec![]);
            world.proc.push_exit(1, vec![], b"connection closed");
            world.head(MAIN);
            world.proc.push_exit(0, vec![], vec![]);
            world.head(MAIN);
            world.claim(CLAIM_UID);
            world.proc.push_exit(0, br#"{"manifest":""}"#, vec![]); // inspect upgrade strategy
            world.proc.push_exit(0, b"deployed", vec![]);
            world.workload(1);
            world.confirm_status(MAIN);
            Ok(())
        })
        .given("Forge can observe a replacement claim after confirming the release ref", |world, _| {
            world.prepare(CLAIM_UID);
            world.proc.push_exit(0, vec![], vec![]);
            world.proc.push_exit(0, vec![], vec![]);
            world.proc.push_exit(0, vec![], vec![]);
            world.head(MAIN);
            world.proc.push_exit(0, vec![], vec![]);
            world.head(MAIN);
            world.claim(ACTION);
            Ok(())
        })
        .given("Forge can verify a passing receipt while remote main points to a newer revision", |world, _| {
            world.receipt(true);
            world.proc.push_exit(0, b"mission-control", vec![]);
            world.proc.push_exit(0, format!("{OLD}\trefs/heads/main\n"), vec![]);
            Ok(())
        })
        .when("the operator requests promotion and the remote release ref is absent", |world, _| world.invoke())
        .when("the operator requests release promotion", |world, _| world.invoke())
        .when("the operator repeats the promotion", |world, _| world.invoke())
        .then("the promoted revision and claim reach one guarded activation request", |world, _| {
            let report = world.result.as_ref().unwrap().as_ref().map_err(Clone::clone)?;
            ensure(report.commit == MAIN && report.claim == CLAIM && report.claim_uid == CLAIM_UID && report.deployment.is_some() && report.helm_revision==Some(7) && report.role.as_deref()==Some("pg-proxy"), "wrong activation identity or Helm revision")?;
            let requests = world.proc.recorded_requests();
            let activation: Vec<_> = requests.iter().filter(|r| r.argv.iter().any(|a| a == "upgrade")
                && !r.argv.iter().any(|a| a.starts_with("--dry-run"))).collect();
            ensure(
                requests.iter().filter(|r| r.argv.last() == Some(&format!("{MAIN}:refs/heads/release"))).count() == 1
                && activation.len() == 1
                && activation[0].argv.contains(&format!("release.commit={MAIN}"))
                && activation[0].argv.contains(&format!("release.claim={CLAIM}"))
                && activation[0].argv.contains(&format!("release.claimUid={CLAIM_UID}"))
                && activation[0].argv.contains(&"--rollback-on-failure".into()),
                "activation did not receive the admitted commit and PVC under atomic Helm apply",
            )
        })
        .then("the receipt is rejected before Git, claim lookup, or activation", |world, _| {
            world.rejected("full verification")?;
            ensure(world.proc.recorded_requests().is_empty(), "failed main touched a subprocess")
        })
        .then("Forge rejects the claim without moving release or applying Helm", |world, _| {
            world.rejected("PVC identity")?;
            world.no_mutation()
        })
        .then("Forge reports the preflight failure without moving release or activating the role", |world, _| {
            world.rejected("preflight refused")?;
            world.no_mutation()
        })
        .then("Forge rejects the update without issuing any Helm request", |world, _| {
            world.rejected("preserving its history")?;
            ensure(world.proc.recorded_requests().iter().all(|r| !r.argv.iter().any(|a| a == "upgrade")), "divergence reached Helm")?;
            world.no_mutation()
        })
        .then("Forge reports the current deployment without a Git write or another activation", |world, _| {
            ensure(
                matches!(&world.result, Some(Ok(report)) if report.deployment.is_none() && report.commit == MAIN && report.claim == CLAIM),
                "replay did not resolve to the existing activation",
            )?;
            world.no_mutation()
        })
        .then("Forge activates the confirmed revision after exactly one push", |world, _| {
            ensure(
                matches!(&world.result, Some(Ok(report)) if report.commit == MAIN && report.claim == CLAIM && report.deployment.is_some())
                    && world.push_count() == 1 && world.activation_count() == 1,
                "an ambiguous push was not reconciled before one activation",
            )
        })
        .then("the release branch stays advanced and Forge issues no activation request", |world, _| {
            world.rejected("PVC identity")?;
            ensure(world.push_count() == 1 && world.activation_count() == 0, "claim drift reached live Helm or caused a second push")
        })
        .then("no build, claim lookup, Git write, or Helm request follows", |world, _| {
            world.rejected("tested remote main revision")?;
            let requests = world.proc.recorded_requests();
            ensure(
                requests.len() == 2 && requests[1].argv.last().is_some_and(|arg| arg == "refs/heads/main"),
                "an obsolete protected receipt proceeded past the remote main check",
            )
        });
    let feature = include_str!("../../features/forge_runtime_release_promotion.feature");
    assert_eq!(verify(feature, &steps).unwrap().scenarios, 9);
}

/// A second release can land during the Helm preflight. An earlier push
/// receipt cannot authorize replacing the now-current release.
#[test]
fn newer_release_during_final_helm_preflight_prevents_stale_activation() {
    let mut world = World::default();
    world.prepare(CLAIM_UID);
    world.proc.push_exit(0, vec![], vec![]); // first publication
    world.proc.push_exit(0, vec![], vec![]); // admission dry run
    world.proc.push_exit(0, vec![], vec![]); // release push
    world.head(MAIN);
    world.proc.push_exit(0, vec![], vec![]); // Helm apply preflight
    world.head(OLD); // now a different remote head
    world.invoke().unwrap();
    world
        .rejected("release advanced during activation preflight")
        .unwrap();
    assert_eq!(world.push_count(), 1);
    assert_eq!(world.activation_count(), 0);
}

#[test]
fn accepted_helm_apply_with_lost_readiness_or_a_replaced_record_emits_no_success_receipt() {
    for (ready, replace_probe) in [(0, false), (1, true), (1, false)] {
        let mut w = World::default();
        w.prepare(CLAIM_UID);
        w.proc.push_exit(0, vec![], vec![]); // release ref absent
        w.proc.push_exit(0, vec![], vec![]); // dry run
        w.proc.push_exit(0, vec![], vec![]); // release push
        w.head(MAIN);
        w.proc.push_exit(0, vec![], vec![]); // live apply's preflight
        w.head(MAIN);
        w.claim(CLAIM_UID);
        w.proc.push_exit(0, br#"{"manifest":""}"#, vec![]); // inspect upgrade strategy
        w.proc.push_exit(0, b"deployed", vec![]);
        w.workload_readback(ready, replace_probe);
        if ready == 1 && !replace_probe {
            w.confirm_status(OLD);
        }
        w.invoke().unwrap();
        w.rejected(if ready == 0 || replace_probe {
            "deployment readiness"
        } else {
            "Helm activation identity"
        })
        .unwrap();
        assert_eq!((w.push_count(), w.activation_count()), (1, 1));
    }
}

#[test]
fn replay_of_a_healthy_deployment_with_a_changed_checksum_refuses_the_activation_receipt() {
    let mut w = World::default();
    w.prepare(CLAIM_UID);
    w.head(MAIN);
    w.workload(1);
    w.status_with_checksum(MAIN, &"0".repeat(64));
    w.invoke().unwrap();
    w.rejected("deployed role checksum").unwrap();
    w.no_mutation().unwrap();
    assert!(w
        .proc
        .recorded_requests()
        .last()
        .unwrap()
        .argv
        .iter()
        .any(|v| v == "configmap/forge-pg-proxy"));
}

#[test]
fn promotion_rejects_incomplete_main_source_before_cluster_or_git_mutation() {
    let mut world = World::default();
    world.receipt_with_tree(true, serde_json::Value::Null);
    world.invoke().unwrap();
    world
        .rejected("receipt does not prove full verification")
        .unwrap();
    assert!(world.proc.recorded_requests().is_empty());
}

/// Exercise both CI routes with identical protected evidence, including an older action
/// on the same source. The next expected operation is the actual role-specific PVC read.
#[test]
fn planner_promotion_reaches_only_its_bound_claim_after_action_specific_admission() {
    for current in [false, true] {
        let mut w = World::default();
        super::planner::seed(&w.fs, current);
        w.fs.seed_file(super::CI_ARTIFACT, BINARY);
        w.proc.push_exit(0, b"mission-control", vec![]);
        w.proc
            .push_exit(0, format!("{MAIN}\trefs/heads/main\n"), vec![]);
        w.proc.push_exit(0, completed_job(RuntimeRole::Ci), vec![]);
        for resource in ["configmap/forge-ci", "deployment/forge-ci"] {
            w.proc
                .push_exit(0, super::planner::registry_observation(resource), vec![]);
        }
        if current {
            // A replaced role claim MUST still fence this otherwise verified artifact.
            w.proc.push_exit(0,json!({"metadata":{"namespace":"cicd","name":"forge-ci-planner-artifacts","uid":ACTION},
                                      "status":{"phase":"Bound"}}).to_string(),vec![]);
        }
        w.invoke_role(RuntimeRole::Ci, super::CI_ARTIFACT).unwrap();
        let looked_up = w
            .proc
            .recorded_requests()
            .iter()
            .filter(|r| r.argv.iter().any(|a| a == "pvc/forge-ci-planner-artifacts"))
            .count();
        assert_eq!(looked_up, usize::from(current));
        w.rejected(if current {
            "release PVC identity"
        } else {
            "build attestation is unavailable"
        })
        .unwrap();
        w.no_mutation().unwrap();
    }
}
