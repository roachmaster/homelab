//! Offline coverage of `runtime_release::ci_smoke` end-to-end and error paths.

use super::{
    allocate_namespace, cleanup, install, observe, provenance, require_planner_attestation, run,
    VerifyInput,
};
use crate::config::K8sConfig;
use crate::error::K8sError;
use crate::port::{HelmRequest, HelmResponse, K3sRequest, K3sResponse};
use crate::runtime_release::{CompletedBuild, Input, RuntimeRole, SMOKE_RESULTS_ROOT};
use forge_ci_common::native_policy::{
    native_coverage, native_phases_for_scope, native_policy_sha256, native_stage_evidence,
};
use forge_ci_common::pipeline_policy::{plan_pipeline, PipelineScope};
use forge_ci_common::release_inputs::roles;
use forge_clients::fs::{FsError, FsRequest, FsResponse, MemoryFsClient};
use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

const ACTION: &str = "11111111-2222-4333-8444-555555555555";
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TREE: &str = "cccccccccccccccccccccccccccccccccccccccc";
const NS_UID: &str = "aaaaaaaa-1111-4111-8111-111111111111";
const BUILD_UID: &str = "bbbbbbbb-2222-4222-8222-222222222222";
const REBUILD_JOB_UID: &str = "dddddddd-3333-4333-8333-333333333333";
const REBUILD_POD_UID: &str = "eeeeeeee-4444-4444-8444-444444444444";
const SMOKE_JOB_UID: &str = "ffffffff-5555-4555-8555-555555555555";
const SMOKE_POD_UID: &str = "12121212-6666-4666-8666-666666666666";

fn hex64(b: u8) -> String {
    std::iter::repeat_n(b as char, 64).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn image_ref() -> String {
    let values: serde_yaml_ng::Value = serde_yaml_ng::from_str(include_str!(
        "../../../../../../resources/deploy/k8s/environments/mission-control/forge-ci.yaml"
    ))
    .unwrap();
    values["image"].as_str().unwrap().to_owned()
}

fn artifact_path() -> PathBuf {
    PathBuf::from("/mnt/data/homelab-build/run-1/output/target/release/forge-ci-service")
}

fn release_name() -> String {
    format!("forge-ci-smoke-{}", &COMMIT[..8])
}

fn make_input(sha256: String) -> Input {
    Input {
        role: RuntimeRole::Ci,
        artifact: artifact_path(),
        commit: COMMIT.into(),
        sha256,
    }
}

fn captured_request_bytes() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "action_id": ACTION,
        "branch_scope": "main",
        "candidate_commit": COMMIT,
        "candidate_tree": TREE,
        "bundle_sha256": hex64(b'e'),
    }))
    .unwrap()
}

fn release_inputs_bytes(ci_sha: &str, portal_manifest_sha: &str) -> Vec<u8> {
    let mut role_map = Map::new();
    for r in roles() {
        let sha = if r.name == "ci" {
            ci_sha.to_string()
        } else {
            hex64(b'7')
        };
        let count = if r.name == "portal" { 8 } else { 1 };
        role_map.insert(
            r.name.clone(),
            json!({
                "binary": format!("bin/{}", r.binary),
                "byte_count": 4096,
                "file_count": count,
                "sha256": sha,
                "files_sha256": hex64(b'6'),
            }),
        );
    }
    serde_json::to_vec(&json!({
        "schema_version": 1,
        "action_id": ACTION,
        "source_tree": TREE,
        "source_commit": COMMIT,
        "policy_sha256": native_policy_sha256(),
        "portal_manifest_sha256": portal_manifest_sha,
        "cargo_lock_sha256": hex64(b'4'),
        "toolchain_sha256": hex64(b'5'),
        "compiler_env": { "RUSTC": "rustc" },
        "build_config": { "profile": "release" },
        "host_platform": "linux-x86_64",
        "roles": role_map,
    }))
    .unwrap()
}

fn receipt_json(req_sha: &str, release_inputs_raw: &[u8], portal_manifest_sha: &str) -> Value {
    let checks: Vec<_> = native_phases_for_scope("main")
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
        .collect();
    let mut r = json!({
        "version": 4,
        "action_id": ACTION,
        "branch_scope": "main",
        "candidate_commit": COMMIT,
        "expected_main": COMMIT,
        "candidate_tree": TREE,
        "request_sha256": req_sha,
        "verification_profile": "forge-sdlc-jenkins-v4",
        "gate_manifest_sha256": "forge-sdlc-jenkins-v4:main",
        "status": "passed",
        "failure": null,
        "cleanup_confirmed": true,
        "coverage": native_coverage("main").unwrap(),
        "checks": checks,
        "artifact_export": { "manifest_sha256": portal_manifest_sha },
        "release_build_inputs": {
            "schema_version": 1,
            "role_count": roles().len(),
            "manifest_sha256": sha256_hex(release_inputs_raw),
            "portal_manifest_sha256": portal_manifest_sha,
        },
    });
    let phases = native_stage_evidence("main", &r["checks"], None).unwrap();
    r.as_object_mut()
        .unwrap()
        .extend(phases.as_object().unwrap().clone());
    r
}

fn build_pod_spec(image: &str, artifact: &Path) -> Value {
    let restricted = json!({"allowPrivilegeEscalation": false, "readOnlyRootFilesystem": true});
    json!({
        "automountServiceAccountToken": false,
        "restartPolicy": "Never",
        "securityContext": {"runAsNonRoot": true},
        "nodeSelector": {"kubernetes.io/hostname": "mission-control"},
        "volumes": [
            {"name": "source", "hostPath": {"path": artifact.to_string_lossy(), "type": "File"}}
        ],
        "initContainers": [
            {"name": "copy-binary", "image": image, "securityContext": restricted},
            {"name": "verify-binary", "image": image, "securityContext": restricted},
            {"name": "observed-binary-digest", "image": image, "securityContext": restricted},
            {"name": "planner", "image": image, "securityContext": restricted, "command": ["/runtime/forge-ci-service", "--config", "/declaration/config.json"]},
            {"name": "without-token", "image": image, "securityContext": restricted},
        ],
        "containers": [
            {"name": "plan", "image": image, "securityContext": restricted}
        ],
    })
}

fn rebuild_pod_spec(image: &str, peers: bool) -> Value {
    let mut init = Vec::new();
    for idx in 0..9 {
        let name = match idx {
            2 => "verify-inputs",
            8 => "build",
            _ => "stage",
        };
        let mut obj = json!({"name": name, "image": image});
        if idx == 8 && peers {
            obj["command"] = json!(["/usr/local/cargo/bin/cargo"]);
            obj["args"] = json!([
                "build",
                "--manifest-path",
                "/source/src/rust/ci/Cargo.toml",
                "--locked",
                "--offline",
                "--release",
                "-p",
                "forge-ci",
                "--bin",
                "forge-ci-service"
            ]);
        }
        if idx == 5 {
            obj["command"] = json!(["/usr/bin/git", "checkout", COMMIT]);
        }
        init.push(obj);
    }
    json!({
        "automountServiceAccountToken": false,
        "restartPolicy": "Never",
        "securityContext": {"runAsNonRoot": true},
        "nodeSelector": {"kubernetes.io/hostname": "mission-control"},
        "volumes": [{"name": "sealed", "emptyDir": {}}],
        "initContainers": init,
        "containers": [
            {"name": "sealed-input-digests", "image": image, "command": ["/usr/bin/sha256sum", "/sealed/candidate.bundle", "/sealed/cargo-registry.tar"]},
            {"name": "verify-binary", "image": image, "command": ["/usr/bin/sha256sum", "/out/target/release/forge-ci-service"]},
        ],
    })
}

fn job_manifest(
    name: &str,
    uid: &str,
    labels_val: &Value,
    annotations: Value,
    spec: Value,
) -> Value {
    json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": name,
            "uid": uid,
            "annotations": annotations,
        },
        "spec": {
            "backoffLimit": 0,
            "activeDeadlineSeconds": 180,
            "template": {
                "metadata": { "labels": labels_val },
                "spec": spec,
            },
        },
    })
}

#[derive(Clone, Default)]
struct FakeHelm {
    fail_on_template: bool,
    fail_on_upgrade_dry_run: Option<bool>,
}

impl IoClient for FakeHelm {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            HelmRequest::RuntimeSmokeTemplate {
                release, values, ..
            } => {
                if self.fail_on_template {
                    return Ok(HelmResponse {
                        exit_code: 1,
                        stdout: String::new(),
                        stderr: "template boom".into(),
                    });
                }
                let is_rebuild = values.get("role").is_some_and(|v| v == "ci-build");
                let labels = json!({"forge.thedevex.com/runtime-smoke": release});
                let manifest = if is_rebuild {
                    job_manifest(
                        &format!("{release}-build"),
                        REBUILD_JOB_UID,
                        &labels,
                        json!({}),
                        rebuild_pod_spec(
                            &image_ref(),
                            values.get("workspaceLayout").is_some_and(|v| v == "peers"),
                        ),
                    )
                } else {
                    job_manifest(
                        &release,
                        SMOKE_JOB_UID,
                        &labels,
                        json!({}),
                        build_pod_spec(&image_ref(), &artifact_path()),
                    )
                };
                Ok(HelmResponse {
                    exit_code: 0,
                    stdout: serde_yaml_ng::to_string(&manifest).unwrap(),
                    stderr: String::new(),
                })
            }
            HelmRequest::RuntimeSmokeUpgrade { dry_run, .. } => {
                if self.fail_on_upgrade_dry_run == Some(dry_run) {
                    return Ok(HelmResponse {
                        exit_code: 2,
                        stdout: String::new(),
                        stderr: "upgrade boom".into(),
                    });
                }
                Ok(HelmResponse {
                    exit_code: 0,
                    stdout: "ok".into(),
                    stderr: String::new(),
                })
            }
            _ => Err(K8sError::Validation("unexpected helm request".into())),
        }
    }
}

struct DynamicK3s {
    peers: bool,
    ci_sha: String,
    tamper_plan_log: bool,
    tamper_verify_binary_log: bool,
    tamper_cleanup_stdout: bool,
    fail_wait_job: Option<String>,
}

impl Default for DynamicK3s {
    fn default() -> Self {
        Self {
            peers: false,
            ci_sha: String::new(),
            tamper_plan_log: false,
            tamper_verify_binary_log: false,
            tamper_cleanup_stdout: false,
            fail_wait_job: None,
        }
    }
}

impl IoClient for DynamicK3s {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let rel = release_name();
        let build_job_name = format!("{rel}-build");
        let ok = |v: Value| K3sResponse {
            exit_code: 0,
            stdout: v.to_string().into_bytes(),
            stderr: String::new(),
        };
        let ok_str = |s: String| K3sResponse {
            exit_code: 0,
            stdout: s.into_bytes(),
            stderr: String::new(),
        };
        match request {
            K3sRequest::Hostname => Ok(ok_str("mission-control\n".into())),
            K3sRequest::RuntimeMainCommit => Ok(ok_str(format!("{COMMIT}\n"))),
            K3sRequest::CreateRuntimeSmokeNamespace { namespace } => Ok(ok(json!({
                "metadata": {"name": namespace, "uid": NS_UID}
            }))),
            K3sRequest::DeleteRuntimeSmokeNamespace { .. } => Ok(ok_str(String::new())),
            K3sRequest::KubectlWait { target, .. } => {
                if self.fail_wait_job.as_deref() == Some(target.as_str()) {
                    return Ok(K3sResponse {
                        exit_code: 1,
                        stdout: Vec::new(),
                        stderr: "wait failed".into(),
                    });
                }
                Ok(ok_str(String::new()))
            }
            K3sRequest::KubectlGet {
                resource,
                namespace,
                ..
            } => {
                if resource == format!("job/forge-ci-main-build-{COMMIT}") {
                    let args = [
                        "build",
                        "--manifest-path",
                        if self.peers {
                            "/source/src/rust/ci/Cargo.toml"
                        } else {
                            "/source/src/rust/Cargo.toml"
                        },
                        "--locked",
                        "--offline",
                        "--release",
                        "-p",
                        "forge-ci",
                        "--bin",
                        "forge-ci-service",
                    ];
                    return Ok(ok(json!({
                        "metadata": {
                            "uid": BUILD_UID,
                            "annotations": {"forge.thedevex.com/source-commit": COMMIT}
                        },
                        "status": {"conditions": [{"type": "Complete", "status": "True"}]},
                        "spec": {"template": {"spec": {
                            "volumes": [
                                {"name": "output", "hostPath": {"path": "/mnt/data/homelab-build/run-1/output"}},
                                {"name": "source", "hostPath": {"type": "Directory"}}
                            ],
                            "containers": [{
                                "image": image_ref(),
                                "command": ["/usr/local/cargo/bin/cargo"],
                                "args": args,
                                "env": [{"name": "CARGO_TARGET_DIR", "value": "/out/target"}],
                                "volumeMounts": [
                                    {"name": "output", "mountPath": "/out", "readOnly": false},
                                    {"name": "source", "mountPath": "/source", "readOnly": true}
                                ]
                            }]
                        }}}
                    })));
                }
                if resource == "configmap/forge-ci" {
                    let reg_sha = hex64(b'd');
                    return Ok(ok(json!({
                        "metadata": {
                            "labels": {"app.kubernetes.io/managed-by": "Helm"},
                            "name": "forge-ci",
                            "namespace": "cicd",
                            "generation": 7,
                            "annotations": {
                                "meta.helm.sh/release-name": "forge-ci",
                                "meta.helm.sh/release-namespace": "cicd"
                            }
                        },
                        "data": {
                            "registry-checksum": format!("{reg_sha}  /source/registry.tar"),
                            "native.json": json!({"cargo_registry": format!("/opt/forge-ci/cargo-registry-v4-{}", &reg_sha[..16])}).to_string()
                        }
                    })));
                }
                if resource == "deployment/forge-ci" {
                    return Ok(ok(json!({
                        "metadata": {
                            "labels": {"app.kubernetes.io/managed-by": "Helm"},
                            "name": "forge-ci",
                            "namespace": "cicd",
                            "generation": 7,
                            "annotations": {
                                "meta.helm.sh/release-name": "forge-ci",
                                "meta.helm.sh/release-namespace": "cicd"
                            }
                        },
                        "status": {"availableReplicas": 1, "observedGeneration": 7},
                        "spec": {"template": {"spec": {
                            "volumes": [
                                {"name": "registry-archive", "hostPath": {"path": "/mnt/data/homelab-build/native-run/cargo-registry.tar", "type": "File"}},
                                {"name": "declaration", "configMap": {"name": "forge-ci"}}
                            ],
                            "initContainers": [{
                                "name": "verify-registry",
                                "command": ["/usr/bin/sha256sum", "--check", "--strict", "/declaration/registry-checksum"]
                            }]
                        }}}
                    })));
                }
                let ns = namespace.clone().unwrap_or_default();
                let labels = json!({"forge.thedevex.com/runtime-smoke": rel});
                if resource == format!("job/{build_job_name}") {
                    let mut job = job_manifest(
                        &build_job_name,
                        REBUILD_JOB_UID,
                        &labels,
                        json!({
                            "forge.thedevex.com/source-commit": COMMIT,
                            "forge.thedevex.com/source-bundle-sha256": hex64(b'e'),
                            "forge.thedevex.com/cargo-registry-sha256": hex64(b'd'),
                            "forge.thedevex.com/artifact-sha256": self.ci_sha,
                        }),
                        rebuild_pod_spec(&image_ref(), self.peers),
                    );
                    job["metadata"]["namespace"] = json!(ns);
                    return Ok(ok(job));
                }
                if resource == format!("job/{rel}") {
                    let mut job = job_manifest(
                        &rel,
                        SMOKE_JOB_UID,
                        &labels,
                        json!({
                            "forge.thedevex.com/source-commit": COMMIT,
                            "forge.thedevex.com/artifact-sha256": self.ci_sha,
                            "forge.thedevex.com/runtime-role": "ci",
                        }),
                        build_pod_spec(&image_ref(), &artifact_path()),
                    );
                    job["metadata"]["namespace"] = json!(ns);
                    return Ok(ok(job));
                }
                if resource == "pods" {
                    let mut spec = build_pod_spec(&image_ref(), &artifact_path());
                    let is_rebuild = self.fail_wait_job.is_none() && ns.ends_with("-fixture");
                    let _ = is_rebuild;
                    let _ = &mut spec;
                    // Differentiate via pod selection would require checking selector, so inspect Option on K3sRequest? We didn't capture selector in this match, return both via helper? No, let's check resource + pod_name in WorkloadLogs!
                    unreachable!("handled below")
                }
                if resource.starts_with("namespace/") {
                    if self.tamper_cleanup_stdout {
                        return Ok(ok(json!({})));
                    }
                    return Ok(K3sResponse {
                        exit_code: 1,
                        stdout: Vec::new(),
                        stderr: "Error from server (NotFound): namespace".into(),
                    });
                }
                Err(K8sError::Validation(format!("unexpected get {resource}")))
            }
            K3sRequest::WorkloadLogs { container, .. } => match container.as_str() {
                "verify-inputs" => Ok(ok_str(
                    "/sealed/candidate.bundle: OK\n/sealed/cargo-registry.tar: OK\n".into(),
                )),
                "sealed-input-digests" => Ok(ok_str(format!(
                    "{}  /sealed/candidate.bundle\n{}  /sealed/cargo-registry.tar\n",
                    hex64(b'e'),
                    hex64(b'd')
                ))),
                "verify-binary" => {
                    if self.tamper_verify_binary_log {
                        Ok(ok_str("/runtime/forge-ci-service: FAILED\n".into()))
                    } else if self.ci_sha.is_empty() {
                        Ok(ok_str(String::new()))
                    } else {
                        // Works for both rebuild's verify-binary (hash line) and smoke's verify-binary (: OK)? Wait: distinguish by release!
                        unreachable!("handled below")
                    }
                }
                "observed-binary-digest" => Ok(ok_str(format!(
                    "{}  /runtime/forge-ci-service\n",
                    self.ci_sha
                ))),
                "without-token" => Ok(ok_str("401\n".into())),
                "plan" => {
                    if self.tamper_plan_log {
                        return Ok(ok_str("{}".into()));
                    }
                    let plan = plan_pipeline(PipelineScope::Main);
                    Ok(ok_str(
                        json!({
                            "destination": "ci.pipeline.plan",
                            "contract_version": 1,
                            "request_id": "runtime-smoke",
                            "payload": {
                                "kind": "pipeline_planned",
                                "plan": plan,
                            }
                        })
                        .to_string(),
                    ))
                }
                _ => Err(K8sError::Validation(format!("unexpected log {container}"))),
            },
            _ => Err(K8sError::Validation("unexpected k3s request".into())),
        }
    }
}

struct FullK3s {
    inner: DynamicK3s,
}

impl IoClient for FullK3s {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let rel = release_name();
        match &request {
            K3sRequest::KubectlGet {
                resource,
                selector: Some(sel),
                ..
            } if resource == "pods" => {
                let (pod_name, pod_uid, job_uid, spec) = if sel == &format!("job-name={rel}-build")
                {
                    (
                        format!("{rel}-build-pod"),
                        REBUILD_POD_UID,
                        REBUILD_JOB_UID,
                        rebuild_pod_spec(&image_ref(), self.inner.peers),
                    )
                } else {
                    (
                        format!("{rel}-pod"),
                        SMOKE_POD_UID,
                        SMOKE_JOB_UID,
                        build_pod_spec(&image_ref(), &artifact_path()),
                    )
                };
                Ok(K3sResponse {
                    exit_code: 0,
                    stdout: json!({
                        "items": [{
                            "metadata": {
                                "name": pod_name,
                                "uid": pod_uid,
                                "ownerReferences": [{"kind": "Job", "uid": job_uid, "controller": true}]
                            },
                            "status": {"phase": "Succeeded"},
                            "spec": spec,
                        }]
                    })
                    .to_string()
                    .into_bytes(),
                    stderr: String::new(),
                })
            }
            K3sRequest::WorkloadLogs {
                release, container, ..
            } if container == "verify-binary" => {
                if self.inner.tamper_verify_binary_log {
                    return Ok(K3sResponse {
                        exit_code: 0,
                        stdout: b"/runtime/forge-ci-service: FAILED\n".to_vec(),
                        stderr: String::new(),
                    });
                }
                let out = if release.contains("-build-") {
                    format!(
                        "{}  /out/target/release/forge-ci-service\n",
                        self.inner.ci_sha
                    )
                } else {
                    "/runtime/forge-ci-service: OK\n".into()
                };
                Ok(K3sResponse {
                    exit_code: 0,
                    stdout: out.into_bytes(),
                    stderr: String::new(),
                })
            }
            _ => self.inner.execute(request),
        }
    }
}

#[derive(Clone)]
struct RootSmokeIo(MemoryFsClient);

impl IoClient for RootSmokeIo {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if let FsRequest::ReadRootOwnedFile { ref path, .. } = request {
            if path.to_string_lossy().contains("forge-ci-smoke-chart") {
                return self.0.execute(FsRequest::ReadBytes(path.clone()));
            }
        }
        self.0.execute(request)
    }
}

fn seed_full_fs() -> (
    MemoryFsClient,
    forge_clients::fs::FsService,
    String,
    K8sConfig,
) {
    let mem = MemoryFsClient::new();
    let fs = forge_clients::fs::FsService::from_io(RootSmokeIo(mem.clone()));
    let elf = b"\x7fELF\x02\x01\x01\0fake-planner-binary".to_vec();
    let ci_sha = sha256_hex(&elf);
    mem.seed_file(artifact_path(), elf);

    let req_bytes = captured_request_bytes();
    let req_sha = sha256_hex(&req_bytes);
    let portal_sha = hex64(b'3');
    let rel_inputs_bytes = release_inputs_bytes(&ci_sha, &portal_sha);
    let receipt = receipt_json(&req_sha, &rel_inputs_bytes, &portal_sha);

    let root = Path::new(SMOKE_RESULTS_ROOT);
    mem.seed_protected_dir(root);
    mem.seed_root_owned_file(
        root.join(format!("{ACTION}.json")),
        serde_json::to_vec(&receipt).unwrap(),
    );
    mem.seed_root_owned_file(
        root.join(format!("{ACTION}.captured-request.json")),
        req_bytes,
    );
    mem.seed_root_owned_file(
        root.join(format!("{ACTION}.release-inputs.json")),
        rel_inputs_bytes,
    );

    let kubeconfig = PathBuf::from("/etc/rancher/k3s/k3s.yaml");
    mem.seed_root_owned_file(&kubeconfig, b"apiVersion: v1\nkind: Config\n".to_vec());

    let mut cfg = K8sConfig::default();
    cfg.k3s.kubeconfig_path = Some(kubeconfig.clone());
    cfg.helm.kubeconfig_path = Some(kubeconfig);
    cfg.k3s.context_name = None;
    cfg.helm.kube_context = None;
    (mem, fs, ci_sha, cfg)
}

#[test]
fn run_end_to_end_builds_publishes_attestation_and_reuses_it_on_second_run() {
    smoke_round_trip(false);
}

#[test]
fn peer_smoke_binds_the_ci_workspace_before_rebuild_and_reuses_only_matching_attestation() {
    smoke_round_trip(true);
}

fn smoke_round_trip(peers: bool) {
    let (mem, fs, ci_sha, cfg) = seed_full_fs();
    if peers {
        use forge_ci_common::{native_policy::peer_policy_sha256, release_inputs::*};
        let portal = hex64(b'3');
        let root = Path::new(SMOKE_RESULTS_ROOT);
        let mut packet: Value =
            serde_json::from_slice(&release_inputs_bytes(&ci_sha, &portal)).unwrap();
        let files = workspace_file_map(|path| {
            Ok(if path == PEER_INDEX {
                INDEX_BYTES.to_vec()
            } else {
                path.as_bytes().to_vec()
            })
        })
        .unwrap();
        let digest = workspace_map_sha256(&files);
        packet.as_object_mut().unwrap().remove("cargo_lock_sha256");
        packet["schema_version"] = json!(2);
        packet["policy_sha256"] = json!(peer_policy_sha256());
        packet["workspace_files"] = json!(files);
        packet["workspace_map_sha256"] = json!(digest);
        packet["build_steps"] = json!(peer_build_steps());
        packet["build_commands"] = json!(peer_command_witness());
        let raw = serde_json::to_vec(&packet).unwrap();
        let mut receipt = receipt_json(&sha256_hex(&captured_request_bytes()), &raw, &portal);
        receipt["policy_sha256"] = json!(peer_policy_sha256());
        receipt["release_build_inputs"]["schema_version"] = json!(2);
        receipt["release_build_inputs"]["policy_sha256"] = json!(peer_policy_sha256());
        receipt["release_build_inputs"]["workspace_map_sha256"] = json!(digest);
        mem.seed_root_owned_file(
            root.join(format!("{ACTION}.json")),
            serde_json::to_vec(&receipt).unwrap(),
        );
        mem.seed_root_owned_file(root.join(format!("{ACTION}.release-inputs.json")), raw);
    }
    let k3s = FullK3s {
        inner: DynamicK3s {
            peers,
            ci_sha: ci_sha.clone(),
            ..DynamicK3s::default()
        },
    };
    let input = make_input(ci_sha);
    let first = run(
        &fs,
        &k3s,
        FakeHelm::default(),
        &cfg,
        VerifyInput {
            artifact: input.clone(),
            action_id: ACTION.into(),
        },
    )
    .expect("first ci_smoke::run should pass rebuild + smoke + cleanup");
    assert!(first.cleanup_confirmed);

    let verified = super::require_main_verification(&fs, ACTION, COMMIT).unwrap();
    if peers {
        let mut proxy = input.clone();
        proxy.role = RuntimeRole::PgProxy;
        proxy.sha256 = hex64(b'7');
        provenance::require_peer_role(&fs, &verified, &proxy, true).unwrap();
        assert!(provenance::require_peer_role(&fs, &verified, &proxy, false).is_err());
        proxy.sha256 = hex64(b'8');
        assert!(provenance::require_peer_role(&fs, &verified, &proxy, true).is_err());
    }
    let attestation_id = require_planner_attestation(
        &fs,
        &k3s,
        &input,
        &CompletedBuild {
            canonical_paths: false,
            peers,
            uid: BUILD_UID.into(),
            image: image_ref(),
        },
        &verified,
    )
    .unwrap();
    assert!(!attestation_id.is_empty());

    // Second run finds the published attestation and takes the `needs_build == false` path.
    let second = run(
        &fs,
        &k3s,
        FakeHelm::default(),
        &cfg,
        VerifyInput {
            artifact: input,
            action_id: ACTION.into(),
        },
    )
    .expect("second ci_smoke::run should reuse confirmed attestation");
    assert_eq!(second.smoke_job_uid, SMOKE_JOB_UID);
    assert_eq!(second.smoke_pod_uid, SMOKE_POD_UID);
}

#[test]
fn run_and_helpers_reject_bad_config_role_tampered_logs_and_helm_failures() {
    let (mem, fs, ci_sha, mut cfg) = seed_full_fs();
    let k3s = FullK3s {
        inner: DynamicK3s {
            ci_sha: ci_sha.clone(),
            ..DynamicK3s::default()
        },
    };
    let mut wrong_role = make_input(ci_sha.clone());
    wrong_role.role = RuntimeRole::PgProxy;
    assert!(run(
        &fs,
        &k3s,
        FakeHelm::default(),
        &cfg,
        VerifyInput {
            artifact: wrong_role,
            action_id: ACTION.into(),
        }
    )
    .is_err());

    let mut bad_cfg = cfg.clone();
    bad_cfg.helm.kubeconfig_path = Some(PathBuf::from("/etc/other.yaml"));
    assert!(run(
        &fs,
        &k3s,
        FakeHelm::default(),
        &bad_cfg,
        VerifyInput {
            artifact: make_input(ci_sha.clone()),
            action_id: ACTION.into(),
        }
    )
    .is_err());

    bad_cfg.k3s.kubeconfig_path = None;
    assert!(run(
        &fs,
        &k3s,
        FakeHelm::default(),
        &bad_cfg,
        VerifyInput {
            artifact: make_input(ci_sha.clone()),
            action_id: ACTION.into(),
        }
    )
    .is_err());

    cfg.k3s.kubeconfig_path = Some(PathBuf::from("/missing-kubeconfig.yaml"));
    cfg.helm.kubeconfig_path = Some(PathBuf::from("/missing-kubeconfig.yaml"));
    assert!(run(
        &fs,
        &k3s,
        FakeHelm::default(),
        &cfg,
        VerifyInput {
            artifact: make_input(ci_sha.clone()),
            action_id: ACTION.into(),
        }
    )
    .is_err());

    let (_, fs2, ci_sha2, cfg2) = seed_full_fs();
    let bad_plan_k3s = FullK3s {
        inner: DynamicK3s {
            ci_sha: ci_sha2.clone(),
            tamper_plan_log: true,
            ..DynamicK3s::default()
        },
    };
    assert!(run(
        &fs2,
        &bad_plan_k3s,
        FakeHelm::default(),
        &cfg2,
        VerifyInput {
            artifact: make_input(ci_sha2.clone()),
            action_id: ACTION.into(),
        }
    )
    .is_err());

    let bad_helm = FakeHelm {
        fail_on_template: true,
        fail_on_upgrade_dry_run: None,
    };
    assert!(run(
        &fs2,
        &k3s,
        bad_helm,
        &cfg2,
        VerifyInput {
            artifact: make_input(ci_sha2.clone()),
            action_id: ACTION.into(),
        }
    )
    .is_err());

    let bad_dry_helm = FakeHelm {
        fail_on_template: false,
        fail_on_upgrade_dry_run: Some(true),
    };
    assert!(install(
        &fs2,
        &bad_dry_helm,
        "ns-fixture",
        &release_name(),
        BTreeMap::new(),
        false
    )
    .is_err());

    // Direct helper error paths: allocate_namespace & provenance negative cases.
    let ns = allocate_namespace(&fs2, "forge-ci-smoke-aaaaaaaa").unwrap();
    assert!(ns.ends_with("-fixture"));
    assert!(provenance::require_approved_image("docker.io/library/alpine:latest").is_err());

    struct ScriptedK3s(RefCell<VecDeque<(K3sRequest, K3sResponse)>>);
    impl IoClient for ScriptedK3s {
        type Request = K3sRequest;
        type Response = K3sResponse;
        type Error = K8sError;
        fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
            let (expected, resp) = self.0.borrow_mut().pop_front().expect("unexpected request");
            assert_eq!(req, expected);
            Ok(resp)
        }
    }
    let bad_wait = ScriptedK3s(RefCell::new(
        [(
            K3sRequest::KubectlWait {
                namespace: "ns".into(),
                target: "job/rel".into(),
                condition: "condition=Complete".into(),
                timeout_secs: 200,
            },
            K3sResponse {
                exit_code: 1,
                stdout: Vec::new(),
                stderr: "timed out".into(),
            },
        )]
        .into(),
    ));
    let dummy_manifest = serde_yaml_ng::to_string(&job_manifest(
        "rel",
        SMOKE_JOB_UID,
        &json!({}),
        json!({}),
        json!({}),
    ))
    .unwrap();
    let issued = super::IssuedJob::from_manifest(&dummy_manifest, "rel").unwrap();
    assert!(observe(
        &bad_wait,
        "ns",
        "rel",
        &make_input(ci_sha2),
        &image_ref(),
        &issued,
    )
    .is_err());
    assert!(cleanup(
        &FullK3s {
            inner: DynamicK3s {
                tamper_cleanup_stdout: true,
                ..DynamicK3s::default()
            }
        },
        "ns-fixture",
        NS_UID,
    )
    .is_err());
    drop(mem);
}
