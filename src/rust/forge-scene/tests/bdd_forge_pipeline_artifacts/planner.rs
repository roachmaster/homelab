//! External protected evidence and cluster responses consumed by the node staging bridge.
use super::fixtures::{BINARY, MAIN};
use forge_clients::fs::MemoryFsClient;
use forge_ci_common::native_policy::{
    native_coverage, native_gate_contract, native_phases_for_scope,
};
use forge_work::canonical::sha256_hex;
use serde_json::json;

pub(super) const ACTION: &str = "1a000000-0000-4000-8000-000000000001";

pub(super) fn image() -> String {
    include_str!("../../../../../src/resources/deploy/k8s/environments/mission-control/forge-ci.yaml")
        .lines()
        .find_map(|line| line.strip_prefix("image: "))
        .unwrap()
        .to_owned()
}

pub(super) fn registry_observation(resource: &str) -> Vec<u8> {
    let registry = "d".repeat(64);
    let metadata = json!({"name":"forge-ci","namespace":"cicd","generation":2,
        "annotations":{"meta.helm.sh/release-name":"forge-ci","meta.helm.sh/release-namespace":"cicd"}});
    let object = match resource {
        "configmap/forge-ci" => json!({"metadata":metadata,"data":{
            "registry-checksum":format!("{registry}  /source/registry.tar"),
            "native.json":json!({"cargo_registry": format!("/opt/forge-ci/cargo-registry-v4-{}", &registry[..16])}).to_string()
        }}),
        "deployment/forge-ci" => {
            json!({"metadata":metadata,"status":{"observedGeneration":2,"availableReplicas":1},
            "spec":{"template":{"spec":{"volumes":[{"name":"registry-archive","hostPath":{"path":"/mnt/data/homelab-build/cached/cargo-registry.tar","type":"File"}},{"name":"declaration","configMap":{"name":"forge-ci"}}],
            "initContainers":[{"name":"verify-registry","command":["/usr/bin/sha256sum","--check","--strict","/declaration/registry-checksum"]}]}}}})
        }
        _ => panic!("unexpected cluster request {resource}"),
    };
    serde_json::to_vec(&object).unwrap()
}

pub(super) fn seed(fs: &MemoryFsClient, current: bool) -> String {
    seed_action(fs, current, ACTION)
}

pub(super) fn seed_action(fs: &MemoryFsClient, current: bool, action: &str) -> String {
    let root = "/var/lib/forge-provisioning/delivery-ci-results";
    let (tree, bundle, registry) = ("c".repeat(40), "e".repeat(64), "d".repeat(64));
    let captured = json!({"action_id":action,"branch_scope":"main","candidate_commit":MAIN,
        "candidate_tree":tree,"bundle_sha256":bundle})
    .to_string();
    fs.seed_root_owned_file(
        format!("{root}/{action}.captured-request.json"),
        captured.as_bytes(),
    );
    let request = sha256_hex(captured.as_bytes());
    let checks: Vec<_> = native_phases_for_scope("main")
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(i, p)| json!({"index":i,"argv":p.argv,"returncode":0}))
        .collect();
    let mut receipt = json!({"version":4,"action_id":action,"branch_scope":"main","candidate_commit":MAIN,"candidate_tree":tree,
        "expected_main":MAIN,"verification_profile":"forge-sdlc-jenkins-v4","gate_manifest_sha256":native_gate_contract("main").unwrap(),
        "status":"passed","failure":null,"cleanup_confirmed":true,"coverage":native_coverage("main").unwrap(),"checks":checks,"request_sha256":request});
    let phases =
        forge_ci_common::native_policy::native_stage_evidence("main", &receipt["checks"], None)
            .unwrap();
    receipt
        .as_object_mut()
        .unwrap()
        .extend(phases.as_object().unwrap().clone());
    let mut roles = serde_json::Map::new();
    for role in forge_ci_common::release_inputs::roles() {
        roles.insert(
            role.name.clone(),
            json!({"binary":format!("bin/{}",role.binary),
            "byte_count":BINARY.len(),"file_count":if role.name=="portal"{7}else{1},
            "sha256":sha256_hex(BINARY),"files_sha256":"b".repeat(64)}),
        );
    }
    let portal = "7".repeat(64);
    let inventory=json!({"schema_version":1,"source_commit":MAIN,"source_tree":tree,"action_id":action,
        "policy_sha256":forge_ci_common::native_policy::native_policy_sha256(),"cargo_lock_sha256":"c".repeat(64),
        "toolchain_sha256":"d".repeat(64),"host_platform":"fixture","compiler_env":{},"build_config":{},
        "portal_manifest_sha256":portal,"roles":roles}).to_string();
    receipt["artifact_export"] = json!({"manifest_sha256":portal});
    receipt["release_build_inputs"] = json!({"schema_version":1,"role_count":roles.len(),"manifest_sha256":sha256_hex(inventory.as_bytes()),"portal_manifest_sha256":portal});
    fs.seed_root_owned_file(
        format!("{root}/{action}.release-inputs.json"),
        inventory.as_bytes(),
    );
    let receipt = receipt.to_string();
    fs.seed_root_owned_file(format!("{root}/{action}.json"), receipt.as_bytes());
    let (source, binary, image) = (sha256_hex(receipt.as_bytes()), sha256_hex(BINARY), image());
    let mut policy = Vec::new();
    for (name, bytes) in [
        (
            "Chart.yaml",
            include_bytes!("../../../../../src/resources/deploy/k8s/charts/forge-runtime-smoke/Chart.yaml")
                .as_slice(),
        ),
        (
            "templates/ci.yaml",
            include_bytes!(
                "../../../../../src/resources/deploy/k8s/charts/forge-runtime-smoke/templates/ci.yaml"
            )
            .as_slice(),
        ),
        (
            "templates/ci-build.yaml",
            include_bytes!(
                "../../../../../src/resources/deploy/k8s/charts/forge-runtime-smoke/templates/ci-build.yaml"
            )
            .as_slice(),
        ),
    ] {
        policy.extend(name.as_bytes());
        policy.push(0);
        policy.extend(sha256_hex(bytes).as_bytes());
    }
    let policy = sha256_hex(&policy);
    let fingerprint = sha256_hex(
        json!([
            policy,
            source,
            bundle,
            registry,
            "build-fixture",
            image,
            binary
        ])
        .to_string()
        .as_bytes(),
    );
    let attestation = json!({"version":4,"role":"ci","source_ref":"refs/heads/main","source_commit":MAIN,"source_tree":tree,
        "action_id":action,"chart_sha256":policy,"main_receipt_sha256":source,"request_sha256":request,"bundle_sha256":bundle,"registry_sha256":registry,
        "build_uid":"build-fixture","image":image,"artifact_sha256":binary});
    let attestation = json!({"identity":attestation,"rebuild_job_uid":"4a000000-0000-4000-8000-000000000001","rebuild_pod_uid":"5a000000-0000-4000-8000-000000000001","namespace_uid":"6a000000-0000-4000-8000-000000000001","status":"passed","cleanup_confirmed":true,
        "smoke_job_uid":"2a000000-0000-4000-8000-000000000001","smoke_pod_uid":"3a000000-0000-4000-8000-000000000001",
        "namespace":"forge-ci-smoke-aaaaaaaa-12345678-fixture"});
    let file = if current {
        format!("{MAIN}.{action}.{fingerprint}.ci-build-v4.json")
    } else {
        format!("{MAIN}.ci-build.json")
    };
    fs.seed_root_owned_file(format!("{root}/{file}"), attestation.to_string());
    fingerprint
}
