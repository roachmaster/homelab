//! Exercise the release staging bridge with a completed build and memory-only ports.

use forge_clients::{
    fs::{FsError, FsRequest, FsResponse, FsService, MemoryFsClient},
    process::{boot::memory::MemoryProcessClient, ProcessService},
};
use forge_core::{
    bridge::DispatchError,
    ingress::{Envelope, Header, RouteKey},
    io_client::IoClient,
};
use forge_k8s::runtime_release::RuntimeRole;
use forge_k8s::{
    bridge::{CONTRACT_VERSION, ROUTE_RUNTIME_RELEASE_STAGE},
    build_bridge, runtime_release, CliHelmClient, K3sRequest, K3sResponse, K8sBridgeContext,
    K8sBridgeState, K8sCallerContext, K8sConfig, K8sError, K8sPayload, K8sResponse,
    MemoryHttpProbeClient,
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::canonical::sha256_hex;
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

#[path = "bdd_forge_pipeline_artifacts/planner.rs"]
mod planner;

const FEATURE: &str = include_str!("../features/forge_pipeline_artifact_admission.feature");
const ARTIFACT: &str = "/fixture/output/target/release/forge-pg-proxy";
const CI_ARTIFACT: &str = "/fixture/output/target/release/forge-ci-service";
const RELAY_ARTIFACT: &str = "/fixture/output/target/release/forge-event-relay";
const BINARY: &[u8] = b"\x7fELF fixture";
const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SMOKE_RECEIPT: &str =
    "/var/lib/forge-provisioning/delivery-ci-results/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.pg-proxy-smoke.json";
const CI_SMOKE_RECEIPT: &str =
    "/var/lib/forge-provisioning/delivery-ci-results/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.ci-smoke.json";
const RELEASE_DIR: &str =
    "/opt/homelab-forge/releases/forge-runtime-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// Installed staging owns a provisioned root and can lose the durability reply
/// after a successful no-replace rename.
#[derive(Clone)]
struct ReleaseFs(
    MemoryFsClient,
    RuntimeRole,
    Arc<std::sync::atomic::AtomicBool>,
);
impl Default for ReleaseFs {
    fn default() -> Self {
        let fs = MemoryFsClient::new();
        fs.seed_protected_dir("/opt/homelab-forge/releases");
        Self(fs, RuntimeRole::default(), Default::default())
    }
}
impl IoClient for ReleaseFs {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;
    fn execute(&self, request: FsRequest) -> Result<FsResponse, FsError> {
        if self.2.load(Ordering::SeqCst) {
            if matches!(request, FsRequest::PublishDirectory { .. }) {
                self.0.execute(request)?;
                return Err(FsError::Io(
                    "simulated parent sync failure after rename".into(),
                ));
            }
            if matches!(request, FsRequest::ConfirmDirectoryPublication(_)) {
                return Err(FsError::Io("simulated confirmation sync failure".into()));
            }
        }
        self.0.execute(request)
    }
}

#[derive(Clone, Default)]
struct CompletedBuild {
    copy_attempts: Arc<AtomicUsize>,
    fs: ReleaseFs,
}

impl IoClient for CompletedBuild {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: K3sRequest) -> Result<K3sResponse, K8sError> {
        let stdout = match request {
            K3sRequest::KubectlGet {
                resource,
                namespace: Some(namespace),
                ..
            } if namespace == "cicd"
                && (resource == "deployment/forge-ci" || resource == "configmap/forge-ci") =>
            {
                planner::registry_observation(&resource)
            }
            K3sRequest::Hostname => b"mission-control".to_vec(),
            K3sRequest::RuntimeMainCommit => MAIN.as_bytes().to_vec(),
            K3sRequest::KubectlGet {
                resource,
                namespace,
                ..
            } if resource
                == match self.fs.1 {
                    RuntimeRole::PgProxy => {
                        "job/forge-proxy-main-build-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    }
                    RuntimeRole::Ci => {
                        "job/forge-ci-main-build-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    }
                    RuntimeRole::ProxyBootstrap => {
                        "job/forge-boot-build-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    }
                    RuntimeRole::WorkspaceControl => {
                        "job/forge-control-build-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    }
                    RuntimeRole::EventRelay => {
                        "job/forge-relay-build-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    }
                }
                && namespace.as_deref() == Some("cicd") =>
            {
                completed_job(self.fs.1)
            }
            K3sRequest::InstallRuntimeBinary {
                artifact,
                destination,
            } => {
                self.copy_attempts.fetch_add(1, Ordering::SeqCst);
                let FsResponse::Bytes(bytes) = self.fs.execute(FsRequest::ReadBytes(artifact))?
                else {
                    return Err(K8sError::Io("expected binary bytes".into()));
                };
                self.fs.0.seed_root_owned_executable(destination, bytes);
                Vec::new()
            }
            other => {
                return Err(K8sError::Io(format!(
                    "unexpected fixture request: {other:?}"
                )))
            }
        };
        Ok(K3sResponse {
            exit_code: 0,
            stdout,
            stderr: String::new(),
        })
    }
}

fn completed_job(role: RuntimeRole) -> Vec<u8> {
    let (package, binary) = match role {
        RuntimeRole::PgProxy => ("forge-postgres", "forge-pg-proxy"),
        RuntimeRole::Ci => ("forge-ci-service", "forge-ci-service"),
        RuntimeRole::EventRelay => ("forge-postgres", "forge-event-relay"),
        RuntimeRole::ProxyBootstrap => ("forge-k8s", "forge-proxy-bootstrap"),
        RuntimeRole::WorkspaceControl => ("forge-host", "forge-workspace-control"),
    };
    let mut args = vec![
        "build",
        "--manifest-path",
        "/source/src/rust/Cargo.toml",
        "--locked",
        "--offline",
        "--release",
        "-p",
        package,
        "--bin",
        binary,
    ];
    if role == RuntimeRole::EventRelay {
        args.extend(["--features", "jetstream"]);
    }
    let image = if role == RuntimeRole::Ci {
        planner::image()
    } else {
        format!("localhost/forge-base@sha256:{}", "b".repeat(64))
    };
    serde_json::to_vec(&json!({
        "metadata": {
            "uid": "build-fixture",
            "annotations": {"forge.thedevex.com/source-commit": MAIN},
        },
        "status": {"conditions": [{"type": "Complete", "status": "True"}]},
        "spec": {"template": {"spec": {
            "volumes": [
                {"name": "output", "hostPath": {"path": "/fixture/output"}},
                {"name": "source", "hostPath": {"type": "Directory"}},
            ],
            "containers": [{
                "command": ["/usr/local/cargo/bin/cargo"],
                "args": args,
                "image": image,
                "volumeMounts": [
                    {"name": "output", "mountPath": "/out"},
                    {"name": "source", "mountPath": "/source", "readOnly": true},
                ],
                "env": [{"name": "CARGO_TARGET_DIR", "value": "/out/target"}],
            }],
        }}},
    }))
    .unwrap()
}

#[derive(Default)]
struct World {
    build: CompletedBuild,
    validation_error: Option<String>,
    main_action: Option<String>,
    report: Option<Value>,
}

fn dispatch_stage(world: &mut World) -> Result<(), String> {
    let config = K8sConfig::default();
    let bridge = build_bridge(&config).map_err(|error| format!("{error:?}"))?;
    let caller = K8sCallerContext {
        allow_mutation: true,
        allow_dry_run_only: false,
        ..K8sCallerContext::read_only()
    };
    let context = K8sBridgeContext {
        caller,
        state: K8sBridgeState::new(
            config.clone(),
            world.build.clone(),
            CliHelmClient::new(
                config.helm,
                Arc::new(ProcessService::from_io(MemoryProcessClient::new())),
            ),
            MemoryHttpProbeClient::new(),
            Arc::new(FsService::from_io(world.build.fs.clone())),
        ),
    };
    let route = RouteKey::new(ROUTE_RUNTIME_RELEASE_STAGE, CONTRACT_VERSION)
        .map_err(|error| format!("{error:?}"))?;
    let header =
        Header::new(route, "bdd-release-evidence").map_err(|error| format!("{error:?}"))?;
    let payload = K8sPayload::RuntimeReleaseStage(runtime_release::StageInput {
        main_action: world.main_action.clone(),
        artifact: runtime_release::Input {
            role: world.build.fs.1,
            artifact: PathBuf::from(match world.build.fs.1 {
                RuntimeRole::PgProxy => ARTIFACT,
                RuntimeRole::Ci => CI_ARTIFACT,
                RuntimeRole::EventRelay => RELAY_ARTIFACT,
                RuntimeRole::ProxyBootstrap => {
                    "/fixture/output/target/release/forge-proxy-bootstrap"
                }
                RuntimeRole::WorkspaceControl => {
                    "/fixture/output/target/release/forge-workspace-control"
                }
            }),
            commit: MAIN.into(),
            sha256: sha256_hex(BINARY),
        },
    });
    match bridge.dispatch(Envelope::new(header, payload), &context) {
        Ok(response) => {
            let K8sResponse::RuntimeRelease(report) = response.payload else {
                return Err("unexpected stage response".into());
            };
            world.report = Some(serde_json::to_value(report).map_err(|error| error.to_string())?);
        }
        Err(DispatchError::Handler(K8sError::Validation(reason))) => {
            world.validation_error = Some(reason);
        }
        Err(error) => return Err(format!("unexpected stage failure: {error}")),
    }
    Ok(())
}

fn smoke_receipt(checksum: String) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "version": 1,
        "source_ref": "refs/heads/main",
        "source_commit": MAIN,
        "role": "pg-proxy",
        "artifact": {"path": "bin/forge-pg-proxy", "sha256": checksum},
        "status": "passed",
        "cleanup_confirmed": true,
    }))
    .unwrap()
}

#[test]
fn ci_role_stages_only_its_own_binary_with_matching_protected_evidence() {
    let mut world = World::default();
    world.build.fs.1 = RuntimeRole::Ci;
    let fs = world.build.fs.0.clone();
    fs.seed_file(CI_ARTIFACT, BINARY);
    fs.seed_root_owned_file(CI_SMOKE_RECEIPT, smoke_receipt(sha256_hex(BINARY)));
    dispatch_stage(&mut world).unwrap();
    assert!(world
        .validation_error
        .as_ref()
        .unwrap()
        .contains("main action"));
    assert_eq!(world.build.copy_attempts.load(Ordering::SeqCst), 0);

    let mut receipt: Value = serde_json::from_slice(&smoke_receipt(sha256_hex(BINARY))).unwrap();
    receipt["role"] = json!("ci");
    receipt["artifact"]["path"] = json!("bin/forge-ci-service");
    fs.seed_root_owned_file(CI_SMOKE_RECEIPT, serde_json::to_vec(&receipt).unwrap());
    dispatch_stage(&mut world).unwrap();
    assert!(world
        .validation_error
        .as_deref()
        .unwrap()
        .contains("CI staging requires a protected main action"));
    assert_eq!(world.build.copy_attempts.load(Ordering::SeqCst), 0);
    world.main_action = Some(planner::ACTION.into());
    planner::seed(&fs, false);
    dispatch_stage(&mut world).unwrap();
    assert!(world
        .validation_error
        .as_deref()
        .unwrap()
        .contains("attestation is unavailable"));
    assert_eq!(world.build.copy_attempts.load(Ordering::SeqCst), 0);
    planner::seed(&fs, true);
    dispatch_stage(&mut world).unwrap();
    assert_eq!(world.build.copy_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(
        world.report.unwrap()["binaryPath"],
        format!("/opt/homelab-forge/releases/forge-runtime-ci-{MAIN}/bin/forge-ci-service")
    );
}

#[test]
fn event_workers_require_their_own_protected_smoke_receipt() {
    for (role, name, binary) in [
        (RuntimeRole::EventRelay, "event-relay", "forge-event-relay"),
        (
            RuntimeRole::ProxyBootstrap,
            "proxy-bootstrap",
            "forge-proxy-bootstrap",
        ),
        (
            RuntimeRole::WorkspaceControl,
            "workspace-control",
            "forge-workspace-control",
        ),
    ] {
        let mut world = World::default();
        world.build.fs.1 = role;
        let fs = world.build.fs.0.clone();
        let receipt_path =
            format!("/var/lib/forge-provisioning/delivery-ci-results/{MAIN}.{name}-smoke.json");
        fs.seed_file(format!("/fixture/output/target/release/{binary}"), BINARY);
        dispatch_stage(&mut world).unwrap();
        assert!(world.validation_error.as_ref().unwrap().contains("smoke"));
        assert_eq!(world.build.copy_attempts.load(Ordering::SeqCst), 0);

        let mut receipt: Value =
            serde_json::from_slice(&smoke_receipt(sha256_hex(BINARY))).unwrap();
        receipt["role"] = json!(name);
        receipt["artifact"]["path"] = json!(format!("bin/{binary}"));
        fs.seed_root_owned_file(receipt_path, serde_json::to_vec(&receipt).unwrap());
        dispatch_stage(&mut world).unwrap();
        assert_eq!(world.build.copy_attempts.load(Ordering::SeqCst), 1);
        assert_eq!(
            world.report.unwrap()["binaryPath"],
            format!("/opt/homelab-forge/releases/forge-runtime-{name}-{MAIN}/bin/{binary}")
        );
    }
}

#[test]
fn stage_requires_and_uses_protected_runtime_smoke_evidence() {
    let steps = Steps::<World>::new()
        .given("Forge can observe a successful release build whose binary matches its job and supplied checksum", |world, _| {
            world.build.fs.0.seed_file(ARTIFACT, BINARY);
            Ok(())
        })
        .given("the protected verifier can attest the exact runtime artifact and cleanup", |world, _| {
            world.build.fs.0.seed_root_owned_file(SMOKE_RECEIPT, smoke_receipt(sha256_hex(BINARY)));
            Ok(())
        })
        .given("the protected verifier can attest only a different artifact digest", |world, _| {
            world.build.fs.0.seed_root_owned_file(SMOKE_RECEIPT, smoke_receipt("f".repeat(64)));
            Ok(())
        })
        .given("the build user can write JSON without the verifier's authority", |world, _| {
            world.build.fs.0.seed_file(SMOKE_RECEIPT, smoke_receipt(sha256_hex(BINARY)));
            Ok(())
        })
        .when("the release publisher stages that binary without a passing smoke artifact manifest", |world, _| dispatch_stage(world))
        .when("the release publisher admits the candidate binary", |world, _| dispatch_stage(world))
        .then("Forge refuses the request before copying the binary", |world, _| {
            ensure(
                world.build.copy_attempts.load(Ordering::SeqCst) == 0,
                "Forge attempted to copy the release artifact without matching protected smoke evidence",
            )?;
            ensure(
                !world.build.fs.0.recorded_requests().iter().any(|request| matches!(request, FsRequest::CreateProtectedStaging { .. })),
                "Forge created a staging directory before admitting smoke evidence",
            )?;
            ensure(
                world.validation_error.as_deref().is_some_and(|reason| reason.contains("smoke")),
                "Forge did not report a release validation failure for missing or mismatched smoke evidence",
            )
        })
        .then("Forge publishes the verified binary and immutable release record together", |world, _| {
            ensure(world.build.copy_attempts.load(Ordering::SeqCst) == 1, "expected a single verified copy")?;
            let report = world.report.as_ref().ok_or("release report missing")?;
            let binary_path = PathBuf::from(RELEASE_DIR).join("bin/forge-pg-proxy");
            let payload = world.build.fs.execute(FsRequest::ReadBytes(binary_path.clone()))
                .map_err(|error| error.to_string())?;
            let FsResponse::Bytes(receipt) = world.build.fs.execute(
                FsRequest::ReadBytes(PathBuf::from(RELEASE_DIR).join("release.json"))
            ).map_err(|error| error.to_string())? else {
                return Err("published receipt bytes missing".into());
            };
            ensure(payload == FsResponse::Bytes(BINARY.to_vec()), "published binary differs from the tested bytes")?;
            ensure(
                report["binaryPath"] == json!(binary_path)
                    && report["commit"] == MAIN
                    && report["sha256"] == sha256_hex(BINARY)
                    && serde_json::from_slice::<Value>(&receipt).ok().as_ref() == Some(report),
                "published release identity or receipt differs from the admitted binary",
            )
        });
    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 4);
}

#[path = "bdd_forge_pipeline_artifacts/node_release.rs"]
mod node_release;

#[path = "bdd_forge_pipeline_artifacts/promotion.rs"]
mod promotion;

#[test]
fn stage_replay_checks_the_installed_binary_and_original_build_uid_before_acceptance() {
    let mut world = World::default();
    let fs = world.build.fs.0.clone();
    fs.seed_file(ARTIFACT, BINARY);
    fs.seed_root_owned_file(SMOKE_RECEIPT, smoke_receipt(sha256_hex(BINARY)));
    dispatch_stage(&mut world).unwrap();
    let original = world.report.take().expect("first installation");
    dispatch_stage(&mut world).unwrap();
    assert_eq!(world.report.take(), Some(original.clone()));
    let binary = PathBuf::from(RELEASE_DIR).join("bin/forge-pg-proxy");
    let receipt = PathBuf::from(RELEASE_DIR).join("release.json");
    fs.seed_root_owned_executable(&binary, b"wrong bytes");
    dispatch_stage(&mut world).unwrap();
    assert!(world.report.is_none() && world.validation_error.take().unwrap().contains("checksum"));
    fs.seed_root_owned_file(&binary, BINARY);
    dispatch_stage(&mut world).unwrap();
    assert!(world.report.is_none() && world.validation_error.take().unwrap().contains("0755"));
    fs.seed_root_owned_executable(&binary, BINARY);
    let mut other = original;
    other["buildUid"] = json!("replacement-job");
    fs.seed_root_owned_file(&receipt, serde_json::to_vec(&other).unwrap());
    dispatch_stage(&mut world).unwrap();
    assert!(
        world.report.is_none()
            && world
                .validation_error
                .take()
                .unwrap()
                .contains("admitted build")
    );
    fs.execute(FsRequest::RemoveFile(receipt.clone())).unwrap();
    fs.seed_file(&receipt, serde_json::to_vec(&other).unwrap());
    dispatch_stage(&mut world).unwrap();
    assert!(world.report.is_none() && world.validation_error.take().unwrap().contains("ownership"));
    assert_eq!(world.build.copy_attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn a_visible_version_with_unconfirmed_durability_is_retried_without_another_copy() {
    let mut w = World::default();
    let fs = w.build.fs.0.clone();
    fs.seed_file(ARTIFACT, BINARY);
    fs.seed_root_owned_file(SMOKE_RECEIPT, smoke_receipt(sha256_hex(BINARY)));
    w.build.fs.2.store(true, Ordering::SeqCst);
    assert!(dispatch_stage(&mut w).is_err());
    assert!(w.report.is_none());
    assert_eq!(
        fs.execute(FsRequest::IsDir(RELEASE_DIR.into())).unwrap(),
        FsResponse::Bool(true)
    );
    assert!(dispatch_stage(&mut w).is_err());
    w.build.fs.2.store(false, Ordering::SeqCst);
    dispatch_stage(&mut w).unwrap();
    assert_eq!(w.report.unwrap()["sha256"], sha256_hex(BINARY));
    assert_eq!(w.build.copy_attempts.load(Ordering::SeqCst), 1);
}
