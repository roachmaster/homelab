//! Exercise the release staging bridge with a completed build and memory-only ports.

use forge_clients::{
    fs::{FsService, MemoryFsClient},
    process::{boot::memory::MemoryProcessClient, ProcessService},
};
use forge_core::{
    bridge::DispatchError,
    ingress::{Envelope, Header, RouteKey},
    io_client::IoClient,
};
use forge_k8s::{
    bridge::{CONTRACT_VERSION, ROUTE_RUNTIME_RELEASE_STAGE},
    build_bridge, runtime_release, CliHelmClient, K3sRequest, K3sResponse, K8sBridgeContext,
    K8sBridgeState, K8sCallerContext, K8sConfig, K8sError, K8sPayload, MemoryHttpProbeClient,
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::canonical::sha256_hex;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

const FEATURE: &str = include_str!("../features/forge_pipeline_artifact_admission.feature");
const ARTIFACT: &str = "/fixture/output/target/release/forge-pg-proxy";
const BINARY: &[u8] = b"\x7fELF fixture";
const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[derive(Clone, Default)]
struct CompletedBuild {
    copy_attempts: Arc<AtomicUsize>,
}

impl IoClient for CompletedBuild {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: K3sRequest) -> Result<K3sResponse, K8sError> {
        let stdout = match request {
            K3sRequest::Hostname => b"mission-control".to_vec(),
            K3sRequest::RuntimeMainCommit => MAIN.as_bytes().to_vec(),
            K3sRequest::KubectlGet {
                resource,
                namespace,
                ..
            } if resource == "job/forge-proxy-main-build"
                && namespace.as_deref() == Some("cicd") =>
            {
                completed_job()
            }
            K3sRequest::InstallRuntimeBinary { .. } => {
                self.copy_attempts.fetch_add(1, Ordering::SeqCst);
                // No downstream write is needed to observe a copy admitted without evidence.
                return Err(K8sError::Io(
                    "fixture stops after recording a copy attempt".into(),
                ));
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

fn completed_job() -> Vec<u8> {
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
                "args": [
                    "build", "--manifest-path", "/source/src/rust/Cargo.toml", "--locked",
                    "--offline", "--release", "-p", "forge-postgres", "--bin", "forge-pg-proxy",
                ],
                "image": format!("localhost/forge-base@sha256:{}", "b".repeat(64)),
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
    fs: MemoryFsClient,
    build: CompletedBuild,
    rejected: bool,
}

#[test]
fn completed_build_alone_cannot_stage_a_release() {
    let steps = Steps::<World>::new()
        .given("Forge can observe a successful release build whose binary matches its job and supplied checksum", |world, _| {
            world.fs.seed_file(ARTIFACT, BINARY);
            Ok(())
        })
        .when("the release publisher stages that binary without a passing smoke artifact manifest", |world, _| {
            let config = K8sConfig::default();
            let bridge = build_bridge(&config).map_err(|error| format!("{error:?}"))?;
            let mut caller = K8sCallerContext::read_only();
            caller.allow_mutation = true;
            caller.allow_dry_run_only = false;
            let context = K8sBridgeContext {
                caller,
                state: K8sBridgeState::new(
                    config.clone(),
                    world.build.clone(),
                    CliHelmClient::new(config.helm, Arc::new(ProcessService::from_io(MemoryProcessClient::new()))),
                    MemoryHttpProbeClient::new(),
                    Arc::new(FsService::from_io(world.fs.clone())),
                ),
            };
            let route = RouteKey::new(ROUTE_RUNTIME_RELEASE_STAGE, CONTRACT_VERSION).map_err(|e| format!("{e:?}"))?;
            let header = Header::new(route, "bdd-release-evidence").map_err(|e| format!("{e:?}"))?;
            let payload = K8sPayload::RuntimeReleaseStage(runtime_release::Input {
                artifact: PathBuf::from(ARTIFACT),
                commit: MAIN.into(),
                sha256: sha256_hex(BINARY),
            });
            world.rejected = matches!(
                bridge.dispatch(Envelope::new(header, payload), &context),
                Err(DispatchError::Handler(K8sError::Validation(reason))) if reason.contains("smoke"),
            );
            Ok(())
        })
        .then("Forge refuses the request before copying the binary", |world, _| {
            ensure(
                world.build.copy_attempts.load(Ordering::SeqCst) == 0,
                "Forge attempted to copy the release artifact without smoke evidence",
            )?;
            ensure(world.rejected, "Forge did not report a release validation failure for missing smoke evidence")
        });
    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 1);
}
