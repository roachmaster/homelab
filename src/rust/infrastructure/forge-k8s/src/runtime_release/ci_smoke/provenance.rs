//! Bind planner artifacts to a protected main bundle rebuilt in the smoke namespace.

use super::issued_job::IssuedJob;
use super::{checked, ready_pod};
use crate::error::K8sError;
use crate::mcp_release::{invalid, read_json};
use crate::port::{K3sRequest, K3sResponse, KubectlOutput, WorkloadLogTarget};
use crate::runtime_release::{Input, SMOKE_RESULTS_ROOT};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SUBMISSIONS: &str = "/mnt/data/forge-homelab/external-delivery/submissions";
const APPROVED_RUNTIME: &str = include_str!(
    "../../../../../../resources/deploy/k8s/environments/mission-control/forge-ci.yaml"
);

pub(super) fn digest(value: &str) -> bool {
    crate::base_image::sha256_digest(&format!("sha256:{value}"))
}

pub(super) fn require_approved_image(image: &str) -> Result<(), K8sError> {
    let values: serde_yaml_ng::Value = serde_yaml_ng::from_str(APPROVED_RUNTIME)
        .map_err(|_| invalid("invalid built-in runtime declaration"))?;
    if values["image"].as_str() != Some(image) {
        return Err(invalid(
            "main planner build requires the approved Forge base image",
        ));
    }
    Ok(())
}

pub(super) struct Registry {
    archive: String,
    pub(super) sha256: String,
}

fn native_resource(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    resource: &str,
) -> Result<Value, K8sError> {
    let output = checked(
        k3s.execute(K3sRequest::KubectlGet {
            resource: resource.into(),
            namespace: Some("cicd".into()),
            all_namespaces: false,
            selector: None,
            output: Some(KubectlOutput::Json),
        })?,
        "read the authorized native CI declaration",
    )?;
    let value = read_json(&output.stdout)?;
    if value["metadata"]["name"] != "forge-ci"
        || value["metadata"]["namespace"] != "cicd"
        || value["metadata"]["annotations"]["meta.helm.sh/release-name"] != "forge-ci"
        || value["metadata"]["annotations"]["meta.helm.sh/release-namespace"] != "cicd"
    {
        return Err(invalid("expected the live native CI Helm release"));
    }
    Ok(value)
}

/// The existing native verifier owns the registry selection. K3s still
/// checks the bytes copied from its declared archive before using them.
pub(super) fn registry(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
) -> Result<Registry, K8sError> {
    let config = native_resource(k3s, "configmap/forge-ci")?;
    let deployment = native_resource(k3s, "deployment/forge-ci")?;
    let sha256 = config["data"]["registry-checksum"]
        .as_str()
        .and_then(|checksum| checksum.strip_suffix("  /source/registry.tar"))
        .filter(|checksum| digest(checksum))
        .ok_or_else(|| invalid("native CI has no pinned registry archive checksum"))?;
    let settings = config["data"]["native.json"]
        .as_str()
        .ok_or_else(|| invalid("native verifier policy is absent"))
        .and_then(|settings| read_json(settings.as_bytes()))?;
    let spec = &deployment["spec"]["template"]["spec"];
    let volumes = spec["volumes"]
        .as_array()
        .ok_or_else(|| invalid("native CI volumes are unavailable"))?;
    let archive = volumes
        .iter()
        .find(|volume| volume["name"] == "registry-archive" && volume["hostPath"]["type"] == "File")
        .and_then(|volume| volume["hostPath"]["path"].as_str())
        .ok_or_else(|| invalid("native CI has no declared registry archive"))?;
    crate::validation::validate_no_parent_traversal(
        "native CI registry archive",
        Path::new(archive),
    )?;
    if settings["cargo_registry"] != format!("/opt/forge-ci/cargo-registry-v4-{}", &sha256[..16])
        || deployment["status"]["observedGeneration"] != deployment["metadata"]["generation"]
        || deployment["status"]["availableReplicas"]
            .as_u64()
            .unwrap_or_default()
            == 0
        || !volumes.iter().any(|volume| {
            volume["name"] == "declaration" && volume["configMap"]["name"] == "forge-ci"
        })
        || !spec["initContainers"].as_array().is_some_and(|containers| {
            containers.iter().any(|container| {
                container["name"] == "verify-registry"
                    && container["command"]
                        == serde_json::json!([
                            "/usr/bin/sha256sum",
                            "--check",
                            "--strict",
                            "/declaration/registry-checksum"
                        ])
            })
        })
    {
        return Err(invalid(
            "the ready native CI deployment does not bind this registry archive",
        ));
    }
    Ok(Registry {
        archive: archive.into(),
        sha256: sha256.into(),
    })
}

pub(super) struct Bundle {
    peers: bool,
    path: PathBuf,
    pub(super) sha256: String,
}

impl Bundle {
    pub(super) fn values(
        &self,
        artifact: &Input,
        image: &str,
        registry: &Registry,
    ) -> BTreeMap<String, String> {
        [
            ("role".into(), "ci-build".into()),
            (
                "workspaceLayout".into(),
                if self.peers { "peers" } else { "single" }.into(),
            ),
            ("sourceCommit".into(), artifact.commit.clone()),
            ("sha256".into(), artifact.sha256.clone()),
            ("image".into(), image.into()),
            ("bundle".into(), self.path.to_string_lossy().into_owned()),
            ("bundleSha256".into(), self.sha256.clone()),
            ("registry".into(), registry.archive.clone()),
            ("registrySha256".into(), registry.sha256.clone()),
        ]
        .into()
    }
}

pub(super) fn bundle(fs: &dyn FsOps, verified: &Value) -> Result<Bundle, K8sError> {
    let action = verified["action_id"].as_str().unwrap_or_default();
    if !super::canonical_action_id(action) {
        return Err(invalid(
            "expected the canonical main verification action ID",
        ));
    }
    let FsResponse::Bytes(raw) = fs.execute(FsRequest::ReadRootOwnedFile {
        path: Path::new(SMOKE_RESULTS_ROOT).join(format!("{action}.captured-request.json")),
        max_bytes: 16 * 1024,
    })?
    else {
        return Err(invalid(
            "could not read the protected verifier's captured request",
        ));
    };
    if verified["request_sha256"] != format!("{:x}", Sha256::digest(&raw)) {
        return Err(invalid(
            "captured request does not match the completed main verification",
        ));
    }
    let request = read_json(&raw)?;
    if request["action_id"] != action
        || request["branch_scope"] != "main"
        || !request["candidate_commit"]
            .as_str()
            .is_some_and(crate::runtime_release::revision)
        || !request["candidate_tree"]
            .as_str()
            .is_some_and(crate::runtime_release::revision)
        || request["candidate_commit"] != verified["candidate_commit"]
        || request["candidate_tree"] != verified["candidate_tree"]
    {
        return Err(invalid("captured request refers to different main source"));
    }
    let sha256 = request["bundle_sha256"]
        .as_str()
        .filter(|value| digest(value))
        .ok_or_else(|| invalid("captured main request has no source bundle digest"))?;
    Ok(Bundle {
        peers: verified["release_build_inputs"]["schema_version"] == 2,
        path: Path::new(SUBMISSIONS).join(action).join("candidate.bundle"),
        sha256: sha256.into(),
    })
}

pub(super) fn verify_rebuild(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    namespace: &str,
    release: &str,
    artifact: &Input,
    image: &str,
    bundle_sha256: &str,
    registry_sha256: &str,
    build: &super::super::CompletedBuild,
    issued: &IssuedJob,
) -> Result<(String, String), K8sError> {
    let name = format!("{release}-build");
    let target = format!("job/{name}");
    checked(
        k3s.execute(K3sRequest::KubectlWait {
            namespace: namespace.into(),
            target: target.clone(),
            condition: "condition=Complete".into(),
            timeout_secs: 525,
        })?,
        "wait for the isolated main planner rebuild",
    )?;
    let get = |resource, selector| {
        let response = checked(
            k3s.execute(K3sRequest::KubectlGet {
                resource,
                namespace: Some(namespace.into()),
                all_namespaces: false,
                selector,
                output: Some(KubectlOutput::Json),
            })?,
            "inspect the isolated main rebuild",
        )?;
        read_json(&response.stdout)
    };
    let job = get(target.clone(), None)?;
    issued.confirm(&job, namespace)?;
    let annotations = &job["metadata"]["annotations"];
    let spec = &job["spec"]["template"]["spec"];
    let init = spec["initContainers"]
        .as_array()
        .ok_or_else(|| invalid("missing rebuild init stages"))?;
    let tests = spec["containers"]
        .as_array()
        .ok_or_else(|| invalid("missing rebuild checksum stage"))?;
    if annotations["forge.thedevex.com/source-commit"] != artifact.commit
        || annotations["forge.thedevex.com/source-bundle-sha256"] != bundle_sha256
        || annotations["forge.thedevex.com/cargo-registry-sha256"] != registry_sha256
        || annotations["forge.thedevex.com/artifact-sha256"] != artifact.sha256
        || spec["automountServiceAccountToken"] != false
        || init.len() != 9
        || tests.len() != 2
        || !init
            .iter()
            .chain(tests)
            .all(|container| container["image"] == image)
        || init[2]["name"] != "verify-inputs"
        || init[5]["command"]
            .as_array()
            .and_then(|command| command.last())
            .and_then(Value::as_str)
            != Some(artifact.commit.as_str())
        || (build.peers
            && (init[8]["command"] != serde_json::json!(["/usr/local/cargo/bin/cargo"])
                || init[8]["args"]
                    != serde_json::json!([
                        "build",
                        "--manifest-path",
                        if build.canonical_paths {
                            "src/rust/ci/Cargo.toml"
                        } else {
                            "/source/src/rust/ci/Cargo.toml"
                        },
                        "--locked",
                        "--offline",
                        "--release",
                        "-p",
                        "forge-ci",
                        "--bin",
                        "forge-ci-service"
                    ])))
        || init[8]["name"] != "build"
        || tests[0]["name"] != "sealed-input-digests"
        || tests[0]["command"]
            != serde_json::json!([
                "/usr/bin/sha256sum",
                "/sealed/candidate.bundle",
                "/sealed/cargo-registry.tar"
            ])
        || tests[1]["name"] != "verify-binary"
        || tests[1]["command"]
            != serde_json::json!(["/usr/bin/sha256sum", "/out/target/release/forge-ci-service"])
    {
        return Err(invalid(
            "isolated planner rebuild did not run the authorized workload",
        ));
    }
    let uid = job["metadata"]["uid"]
        .as_str()
        .filter(|uid| !uid.is_empty())
        .ok_or_else(|| invalid("isolated main rebuild Job UID is missing"))?;
    let pod = || {
        ready_pod(
            &get("pods".into(), Some(format!("job-name={name}")))?,
            uid,
            spec,
        )
    };
    let (pod_name, pod_uid) = pod()?;
    let logs = |container: &str| {
        checked(
            k3s.execute(K3sRequest::WorkloadLogs {
                namespace: namespace.into(),
                release: pod_name.clone(),
                container: container.into(),
                target: WorkloadLogTarget::Pod,
                tail_lines: 10,
            })?,
            "observe the isolated main rebuild checks",
        )
    };
    if logs("verify-inputs")?.stdout_str().trim()
        != "/sealed/candidate.bundle: OK\n/sealed/cargo-registry.tar: OK"
        || !observed_digests(
            &logs("sealed-input-digests")?.stdout,
            &logs("verify-binary")?.stdout,
            bundle_sha256,
            registry_sha256,
            &artifact.sha256,
        )
        || pod()? != (pod_name, pod_uid.clone())
        || get(target, None)?["metadata"]["uid"] != uid
    {
        return Err(invalid(
            "isolated main rebuild did not reproduce the planner artifact digest",
        ));
    }
    Ok((uid.into(), pod_uid))
}

/// Compare the digests of actual sealed bytes from the observed terminal containers.
pub(super) fn observed_digests(
    inputs: &[u8],
    output: &[u8],
    bundle: &str,
    registry: &str,
    artifact: &str,
) -> bool {
    inputs
        == format!("{bundle}  /sealed/candidate.bundle\n{registry}  /sealed/cargo-registry.tar\n")
            .as_bytes()
        && output == format!("{artifact}  /out/target/release/forge-ci-service\n").as_bytes()
}

/// The isolated rebuild and the staged executable must both reproduce the
/// role bytes captured by the same protected verification action.
pub(super) fn require_role_input(
    fs: &dyn FsOps,
    verified: &super::MainVerification,
    input: &Input,
) -> Result<(), K8sError> {
    let FsResponse::Bytes(raw) = fs.execute(FsRequest::ReadRootOwnedFile {
        path: Path::new(SMOKE_RESULTS_ROOT)
            .join(format!("{}.release-inputs.json", verified.action_id)),
        max_bytes: 128 * 1024,
    })?
    else {
        return Err(invalid("protected release inventory is unavailable"));
    };
    forge_ci_common::release_inputs::verify_role(
        &verified.receipt,
        &raw,
        input.role.name(),
        &input.sha256,
    )
    .map_err(invalid)
}

/// Match the observed Cargo root to the authenticated main packet before staging
/// or promotion of a role named by the peer distribution inventory.
pub(in crate::runtime_release) fn require_peer_role(
    fs: &dyn FsOps,
    verified: &super::MainVerification,
    input: &Input,
    peer_build: bool,
) -> Result<(), K8sError> {
    let peer_receipt = verified.receipt["release_build_inputs"]["schema_version"] == 2;
    if peer_receipt != peer_build {
        return Err(invalid(
            "runtime build workspace differs from protected inventory",
        ));
    }
    if peer_receipt {
        require_role_input(fs, verified, input)?;
    }
    Ok(())
}
