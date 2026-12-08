//! Verify bindings between the protected main action and the disposable smoke.

use super::{check_plan, cleanup, ready_pod, require_main_verification, BuildAttestation};
use crate::config::K3sConfig;
use crate::error::K8sError;
use crate::k3s::args::build_k3s_process_request;
use crate::port::{K3sRequest, K3sResponse, KubectlOutput};
use crate::runtime_release::{CompletedBuild, Input, RuntimeRole, SMOKE_RESULTS_ROOT};
use forge_ci_common::native_policy::{native_coverage, native_phases_for_scope};
use forge_ci_common::pipeline_policy::{plan_pipeline, PipelineScope};
use forge_clients::fs::{FsService, MemoryFsClient};
use forge_clients::process::{StdinPolicy, TimeoutPolicy};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

const ACTION: &str = "11111111-2222-4333-8444-555555555555";
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn main_rebuild_uses_only_the_bundle_digest_from_the_protected_captured_request() {
    let memory = MemoryFsClient::new();
    let fs = FsService::from_io(memory.clone());
    let path = Path::new(SMOKE_RESULTS_ROOT).join(format!("{ACTION}.captured-request.json"));
    let raw = serde_json::to_vec(&json!({
        "action_id": ACTION,
        "branch_scope": "main",
        "candidate_commit": COMMIT,
        "candidate_tree": "c".repeat(40),
        "bundle_sha256": "e".repeat(64)
    }))
    .unwrap();
    let verified = json!({
        "action_id": ACTION,
        "candidate_commit": COMMIT,
        "candidate_tree": "c".repeat(40),
        "request_sha256": format!("{:x}", Sha256::digest(&raw))
    });
    memory.seed_file(&path, raw.clone());
    assert!(super::provenance::bundle(&fs, &verified).is_err());
    memory.seed_root_owned_file(&path, raw.clone());
    assert_eq!(
        super::provenance::bundle(&fs, &verified).unwrap().sha256,
        "e".repeat(64)
    );
    for tree in [Value::Null, json!("C".repeat(40)), json!("short")] {
        let mut request: Value = serde_json::from_slice(&raw).unwrap();
        request["candidate_tree"] = tree.clone();
        let bytes = serde_json::to_vec(&request).unwrap();
        let mut matched = verified.clone();
        matched["candidate_tree"] = tree;
        matched["request_sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
        memory.seed_root_owned_file(&path, bytes);
        assert!(super::provenance::bundle(&fs, &matched).is_err());
    }
    let mut changed = raw;
    changed.push(b'\n');
    memory.seed_root_owned_file(&path, changed);
    assert!(super::provenance::bundle(&fs, &verified).is_err());
}

fn receipt() -> Value {
    let checks: Vec<_> = native_phases_for_scope("main")
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
        .collect();
    let mut receipt = json!({
        "version": 4,
        "action_id": ACTION,
        "branch_scope": "main",
        "candidate_commit": COMMIT,
        "expected_main": COMMIT,
        "candidate_tree": "c".repeat(40),
        "request_sha256": "f".repeat(64),
        "verification_profile": "forge-sdlc-jenkins-v4",
        "gate_manifest_sha256": "forge-sdlc-jenkins-v4:main",
        "status": "passed",
        "failure": null,
        "cleanup_confirmed": true,
        "coverage": native_coverage("main").unwrap(),
        "checks": checks,
    });
    let phases =
        forge_ci_common::native_policy::native_stage_evidence("main", &receipt["checks"], None)
            .unwrap();
    receipt
        .as_object_mut()
        .unwrap()
        .extend(phases.as_object().unwrap().clone());
    receipt
}

#[test]
fn only_an_exact_complete_root_owned_main_action_admits_the_smoke() {
    let memory = MemoryFsClient::new();
    let fs = FsService::from_io(memory.clone());
    let path = Path::new(SMOKE_RESULTS_ROOT).join(format!("{ACTION}.json"));
    memory.seed_file(&path, receipt().to_string());
    assert!(require_main_verification(&fs, ACTION, COMMIT).is_err());
    memory.seed_root_owned_file(&path, receipt().to_string());
    require_main_verification(&fs, ACTION, COMMIT).unwrap();
    assert!(require_main_verification(&fs, "../main", COMMIT).is_err());
    assert!(require_main_verification(&fs, ACTION, &"b".repeat(40)).is_err());
    for (field, value) in [
        ("/branch_scope", json!("branch/example")),
        ("/checks/0/returncode", json!(1)),
        ("/checks", json!([])),
        (
            "/gate_manifest_sha256",
            json!("forge-sdlc-jenkins-v4:branch/example"),
        ),
        ("/failure", json!("cancelled_or_timed_out")),
        ("/failure_kind", json!("infrastructure")),
        ("/phase_results/0/returncode", json!(1)),
        ("/passed_kinds", json!([])),
        ("/candidate_tree", Value::Null),
        ("/candidate_tree", json!("Z".repeat(40))),
        ("/request_sha256", Value::Null),
        ("/status", json!("failed")),
        ("/cleanup_confirmed", json!(false)),
        ("/coverage/database", json!("not_run")),
    ] {
        let mut changed = receipt();
        *changed.pointer_mut(field).unwrap() = value;
        memory.seed_root_owned_file(&path, changed.to_string());
        assert!(
            require_main_verification(&fs, ACTION, COMMIT).is_err(),
            "unexpected admission after changing {field}"
        );
    }
}

#[test]
fn writable_build_outputs_require_independent_source_and_digest_attestation() {
    let memory = MemoryFsClient::new();
    let fs = FsService::from_io(memory.clone());
    let artifact = Input {
        role: RuntimeRole::Ci,
        artifact: "/fixture/forge-ci-service".into(),
        commit: COMMIT.into(),
        sha256: "d".repeat(64),
    };
    let build = CompletedBuild {
        canonical_paths: false,
        peers: false,
        uid: "job-id".into(),
        image: format!("localhost/forge-base@sha256:{}", "e".repeat(64)),
    };
    let main_path = Path::new(SMOKE_RESULTS_ROOT).join(format!("{ACTION}.json"));
    let raw = receipt().to_string();
    memory.seed_root_owned_file(main_path, raw.as_bytes());
    let main = require_main_verification(&fs, ACTION, COMMIT).unwrap();
    let attestation =
        BuildAttestation::new(&artifact, &build, &main, &"e".repeat(64), &"a".repeat(64));
    let expected = json!({
        "version":4, "source_ref":"refs/heads/main", "source_commit":COMMIT,
        "source_tree":"c".repeat(40), "action_id":ACTION, "request_sha256":"f".repeat(64),
        "chart_sha256":attestation.expected["chart_sha256"],"main_receipt_sha256":format!("{:x}", Sha256::digest(raw.as_bytes())),
        "bundle_sha256":"e".repeat(64), "registry_sha256":"a".repeat(64),
        "role":"ci", "build_uid":"job-id", "image": build.image, "artifact_sha256":"d".repeat(64)
    });
    let expected = json!({"identity":expected,"rebuild_job_uid":"4a000000-0000-4000-8000-000000000001","rebuild_pod_uid":"5a000000-0000-4000-8000-000000000001","namespace_uid":"6a000000-0000-4000-8000-000000000001","status":"passed","cleanup_confirmed":true,"smoke_job_uid":ACTION,
        "smoke_pod_uid":"11111111-2222-4333-8444-777777777777","namespace":"forge-ci-smoke-aaaaaaaa-12345678-fixture"});
    let legacy = Path::new(SMOKE_RESULTS_ROOT).join(format!("{COMMIT}.ci-build.json"));
    memory.seed_root_owned_file(legacy, expected.to_string());
    assert!(attestation.confirm(&fs).is_err());
    memory.seed_file(&attestation.path, expected.to_string());
    assert!(attestation.confirm(&fs).is_err());
    memory.seed_root_owned_file(&attestation.path, expected.to_string());
    attestation.confirm(&fs).unwrap();
    for key in [
        "action_id",
        "source_tree",
        "request_sha256",
        "chart_sha256",
        "main_receipt_sha256",
        "bundle_sha256",
        "registry_sha256",
        "image",
        "build_uid",
        "role",
        "artifact_sha256",
    ] {
        let mut stale = expected.clone();
        stale["identity"][key] = json!("other");
        memory.seed_root_owned_file(&attestation.path, stale.to_string());
        assert!(attestation.confirm(&fs).is_err(), "reused stale {key}");
    }
    for (field, value) in [
        ("status", json!("failed")),
        ("cleanup_confirmed", json!(false)),
        ("rebuild_job_uid", Value::Null),
        ("rebuild_pod_uid", json!(ACTION)),
        ("namespace_uid", Value::Null),
        ("smoke_job_uid", Value::Null),
        ("smoke_pod_uid", json!("replacement")),
        ("namespace", json!("wrong-namespace")),
    ] {
        let mut incomplete = expected.clone();
        incomplete[field] = value;
        memory.seed_root_owned_file(&attestation.path, incomplete.to_string());
        assert!(
            attestation.confirm(&fs).is_err(),
            "accepted incomplete {field}"
        );
    }
    memory.seed_root_owned_file(&attestation.path, expected.to_string());
    let replacement_registry =
        BuildAttestation::new(&artifact, &build, &main, &"e".repeat(64), &"b".repeat(64));
    assert!(replacement_registry.confirm(&fs).is_err());
    let different = "11111111-2222-4333-8444-666666666666";
    let mut other_receipt = receipt();
    other_receipt["action_id"] = json!(different);
    memory.seed_root_owned_file(
        Path::new(SMOKE_RESULTS_ROOT).join(format!("{different}.json")),
        other_receipt.to_string(),
    );
    let other_main = require_main_verification(&fs, different, COMMIT).unwrap();
    let other = BuildAttestation::new(
        &artifact,
        &build,
        &other_main,
        &"e".repeat(64),
        &"a".repeat(64),
    );
    assert_ne!(attestation.path, other.path);
    assert!(other.confirm(&fs).is_err());
}

#[test]
fn smoke_requires_one_succeeded_pod_owned_by_the_observed_job() {
    let mut pods = json!({"items":[{
        "metadata":{"name":"planner-123","uid":"pod-uuid","ownerReferences":[{
            "kind":"Job","uid":"job-uuid","controller":true
        }]},
        "status":{"phase":"Succeeded"},
        "spec":{"automountServiceAccountToken":false}
    }]});
    let template = pods["items"][0]["spec"].clone();
    for (field, extra) in [
        ("shareProcessNamespace", json!(true)),
        ("ephemeralContainers", json!([{"name":"unissued"}])),
    ] {
        let mut altered = pods.clone();
        altered["items"][0]["spec"][field] = extra;
        assert!(
            ready_pod(&altered, "job-uuid", &pods["items"][0]["spec"]).is_err(),
            "{field}"
        );
    }
    assert_eq!(
        ready_pod(&pods, "job-uuid", &template).unwrap(),
        ("planner-123".into(), "pod-uuid".into())
    );
    assert!(ready_pod(&pods, "replacement-job", &template).is_err());
    pods["items"][0]["spec"]["automountServiceAccountToken"] = json!(true);
    assert!(ready_pod(&pods, "job-uuid", &template).is_err());
    pods["items"][0]["spec"] = template.clone();
    pods["items"][0]["status"]["phase"] = json!("Running");
    assert!(ready_pod(&pods, "job-uuid", &template).is_err());
    assert!(ready_pod(&json!({"items": []}), "job-uuid", &template).is_err());
}

#[test]
fn the_authorized_response_is_bound_to_the_main_plan_request() {
    let mut plan = json!({
        "contract_version":1,
        "request_id":"runtime-smoke",
        "destination":"ci.pipeline.plan",
        "payload":{"kind":"pipeline_planned","plan":plan_pipeline(PipelineScope::Main)}
    });
    check_plan(plan.to_string().as_bytes()).unwrap();
    plan["payload"]["plan"]["scope"] = json!("branch");
    assert!(check_plan(plan.to_string().as_bytes()).is_err());
    plan["payload"]["plan"]["scope"] = json!("main");
    plan["request_id"] = json!("different-caller");
    assert!(check_plan(plan.to_string().as_bytes()).is_err());
}

struct Requests(RefCell<VecDeque<(K3sRequest, K3sResponse)>>);

impl IoClient for Requests {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: K3sRequest) -> Result<K3sResponse, K8sError> {
        let (expected, response) = self.0.borrow_mut().pop_front().expect("unexpected request");
        assert_eq!(request, expected);
        Ok(response)
    }
}

#[test]
fn planner_rebuild_registry_must_match_the_ready_native_verifier_declaration() {
    let labels = json!({
        "name": "forge-ci",
        "namespace": "cicd",
        "generation": 7,
        "annotations": {
            "meta.helm.sh/release-name": "forge-ci",
            "meta.helm.sh/release-namespace": "cicd"
        }
    });
    let archive = "/mnt/data/homelab-build/native-run/cargo-registry.tar";
    let digest = "f".repeat(64);
    let config = json!({
        "metadata": labels.clone(),
        "data": {
            "registry-checksum": format!("{digest}  /source/registry.tar"),
            "native.json": json!({"cargo_registry": format!("/opt/forge-ci/cargo-registry-v4-{}", &digest[..16])}).to_string()
        }
    });
    let ready = json!({
        "metadata": labels,
        "status": {"availableReplicas": 1, "observedGeneration": 7},
        "spec": {"template":{"spec":{
            "volumes": [
                {"name":"registry-archive","hostPath":{"path":archive,"type":"File"}},
                {"name":"declaration","configMap":{"name":"forge-ci"}}
            ],
            "initContainers": [
                {"name":"verify-registry","command":["/usr/bin/sha256sum","--check","--strict","/declaration/registry-checksum"]}
            ]
        }}}
    });
    for (generation, accepted) in [(7, true), (6, false)] {
        let mut deployment = ready.clone();
        deployment["status"]["observedGeneration"] = json!(generation);
        let requests = Requests(RefCell::new(
            [
                ("configmap/forge-ci", config.clone()),
                ("deployment/forge-ci", deployment),
            ]
            .map(|(resource, response)| {
                (
                    K3sRequest::KubectlGet {
                        resource: resource.into(),
                        namespace: Some("cicd".into()),
                        all_namespaces: false,
                        selector: None,
                        output: Some(KubectlOutput::Json),
                    },
                    K3sResponse {
                        exit_code: 0,
                        stdout: response.to_string().into_bytes(),
                        stderr: String::new(),
                    },
                )
            })
            .into(),
        ));
        assert_eq!(super::provenance::registry(&requests).is_ok(), accepted);
        assert!(requests.0.into_inner().is_empty());
    }
}

#[test]
fn cleanup_requires_an_observed_absent_namespace() {
    let namespace = "forge-ci-smoke-aaaaaaaa-11111111-fixture";
    for (exit_code, stderr, should_pass) in [
        (1, "Error from server (NotFound): namespace", true),
        (1, "Error from server (Forbidden): namespace", false),
        (0, "", false),
    ] {
        let requests = Requests(RefCell::new(
            [
                (
                    K3sRequest::DeleteRuntimeSmokeNamespace {
                        namespace: namespace.into(),
                        uid: ACTION.into(),
                    },
                    K3sResponse {
                        exit_code: 0,
                        stdout: Vec::new(),
                        stderr: String::new(),
                    },
                ),
                (
                    K3sRequest::KubectlWait {
                        namespace: namespace.into(),
                        target: format!("namespace/{namespace}"),
                        condition: "delete".into(),
                        timeout_secs: 180,
                    },
                    K3sResponse {
                        exit_code: 0,
                        stdout: Vec::new(),
                        stderr: String::new(),
                    },
                ),
                (
                    K3sRequest::KubectlGet {
                        resource: format!("namespace/{namespace}"),
                        namespace: None,
                        all_namespaces: false,
                        selector: None,
                        output: Some(KubectlOutput::Json),
                    },
                    K3sResponse {
                        exit_code,
                        stdout: Vec::new(),
                        stderr: stderr.into(),
                    },
                ),
            ]
            .into(),
        ));
        assert_eq!(cleanup(&requests, namespace, ACTION).is_ok(), should_pass);
        assert!(requests.0.into_inner().is_empty());
    }
}

#[test]
fn fixture_deletion_carries_its_uid_and_wait_owns_the_full_deadline() {
    let cfg = K3sConfig::default();
    let namespace = "forge-ci-smoke-aaaaaaaa-11111111-fixture";
    let delete = build_k3s_process_request(
        &cfg,
        &K3sRequest::DeleteRuntimeSmokeNamespace {
            namespace: namespace.into(),
            uid: ACTION.into(),
        },
    )
    .unwrap();
    let StdinPolicy::Bytes(preconditions) = delete.stdin else {
        panic!("namespace deletion must send Kubernetes preconditions");
    };
    let options: Value = serde_json::from_slice(&preconditions).unwrap();
    assert_eq!(options["preconditions"]["uid"], ACTION);
    assert!(delete
        .argv
        .iter()
        .any(|arg| arg == &format!("/api/v1/namespaces/{namespace}")));

    let wait = build_k3s_process_request(
        &cfg,
        &K3sRequest::KubectlWait {
            namespace: namespace.into(),
            target: format!("namespace/{namespace}"),
            condition: "delete".into(),
            timeout_secs: 180,
        },
    )
    .unwrap();
    assert_eq!(
        wait.timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(190))
    );
    assert!(wait.argv.iter().any(|arg| arg == "--request-timeout=185s"));
}

#[test]
fn rebuild_confirms_observed_digests_even_if_an_input_declaration_was_substituted() {
    let capture = |b: &str, r: &str, a: &str| {
        (
            format!("{b}  /sealed/candidate.bundle\n{r}  /sealed/cargo-registry.tar\n"),
            format!("{a}  /out/target/release/forge-ci-service\n"),
        )
    };
    let (bundle, registry, artifact) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
    for (b, r, a, expected) in [
        (&bundle, &registry, &artifact, true),
        (&registry, &bundle, &artifact, false),
        (&bundle, &registry, &bundle, false),
    ] {
        let (i, o) = capture(b, r, a);
        assert_eq!(
            super::provenance::observed_digests(
                i.as_bytes(),
                o.as_bytes(),
                &bundle,
                &registry,
                &artifact
            ),
            expected
        );
    }
    assert!(!super::provenance::observed_digests(
        b"/sealed/candidate.bundle: OK",
        b"/out/target/release/forge-ci-service: OK",
        &bundle,
        &registry,
        &artifact
    ));
}
