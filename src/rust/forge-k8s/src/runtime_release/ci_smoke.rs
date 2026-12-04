//! Run and record the isolated CI planner smoke for a verified main artifact.

use super::{
    completed_build, require_current_main, require_smoke, smoke_receipt_path, validate_artifact,
    verify, CompletedBuild, Input, RuntimeRole, SmokeArtifact, SmokeEvidence, SmokeStatus,
    SMOKE_RECEIPT_LIMIT, SMOKE_RESULTS_ROOT,
};
use crate::config::K8sConfig;
use crate::error::K8sError;
use crate::mcp_release::{invalid, read_json};
use crate::port::{
    HelmRequest, HelmResponse, K3sRequest, K3sResponse, KubectlOutput, WorkloadLogTarget,
};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use forge_jenkins::native_policy::{
    native_coverage, native_gate_contract, native_phases_for_scope,
};
use forge_jenkins::pipeline_policy::{plan_pipeline, PipelineScope};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod provenance;

const CHART_FILES: [(&str, &[u8]); 3] = [
    (
        "Chart.yaml",
        include_bytes!("../../../../../deploy/k8s/charts/forge-runtime-smoke/Chart.yaml"),
    ),
    (
        "templates/ci.yaml",
        include_bytes!("../../../../../deploy/k8s/charts/forge-runtime-smoke/templates/ci.yaml"),
    ),
    (
        "templates/ci-build.yaml",
        include_bytes!(
            "../../../../../deploy/k8s/charts/forge-runtime-smoke/templates/ci-build.yaml"
        ),
    ),
];

/// Exact planner binary and the protected main verification action for its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyInput {
    pub artifact: Input,
    pub action_id: String,
}

/// Job and pod identities observed before the disposable namespace was removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedSmoke {
    source_commit: String,
    artifact_sha256: String,
    main_action_id: String,
    build_job_uid: String,
    smoke_job_uid: String,
    smoke_pod_uid: String,
    namespace: String,
    cleanup_confirmed: bool,
}

fn canonical_action_id(action: &str) -> bool {
    action.len() == 36
        && action.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

pub(super) fn require_main_verification(
    fs: &dyn FsOps,
    action_id: &str,
    commit: &str,
) -> Result<Value, K8sError> {
    if !canonical_action_id(action_id) {
        return Err(invalid(
            "expected the canonical main verification action ID",
        ));
    }
    let FsResponse::Bytes(raw) = fs
        .execute(FsRequest::ReadRootOwnedFile {
            path: Path::new(SMOKE_RESULTS_ROOT).join(format!("{action_id}.json")),
            max_bytes: 128 * 1024,
        })
        .map_err(|_| invalid("protected main verification receipt is unavailable"))?
    else {
        return Err(invalid(
            "protected main verification receipt is unavailable",
        ));
    };
    let receipt = read_json(&raw)?;
    let phases = native_phases_for_scope("main").map_err(|error| invalid(&error))?;
    let gate_contract = native_gate_contract("main").map_err(|error| invalid(&error))?;
    let coverage = native_coverage("main").map_err(|error| invalid(&error))?;
    if receipt["version"] != 4
        || receipt["action_id"] != action_id
        || receipt["branch_scope"] != "main"
        || receipt["candidate_commit"] != commit
        || receipt["expected_main"] != commit
        || receipt["verification_profile"] != "forge-sdlc-jenkins-v4"
        || receipt["gate_manifest_sha256"] != gate_contract
        || receipt["status"] != "passed"
        || receipt.get("failure") != Some(&Value::Null)
        || receipt["cleanup_confirmed"] != true
        || receipt["coverage"] != coverage
        || !receipt["checks"].as_array().is_some_and(|checks| {
            checks.len() == phases.len()
                && checks.iter().zip(phases).enumerate().all(|(index, (check, phase))| {
                    *check == serde_json::json!({"index": index, "argv": phase.argv, "returncode": 0})
                })
        })
    {
        return Err(invalid(
            "receipt does not prove full verification of this main source",
        ));
    }
    Ok(receipt)
}

fn build_attestation_path(input: &Input) -> PathBuf {
    Path::new(SMOKE_RESULTS_ROOT).join(format!("{}.ci-build.json", input.commit))
}

fn build_attestation(input: &Input, build: &CompletedBuild) -> Value {
    serde_json::json!({
        "version": 1,
        "source_ref": "refs/heads/main",
        "source_commit": input.commit,
        "build_uid": build.uid,
        "role": "ci",
        "image": build.image,
        "artifact_sha256": input.sha256
    })
}

fn require_attested_build(
    fs: &dyn FsOps,
    input: &Input,
    build: &CompletedBuild,
) -> Result<(), K8sError> {
    let path = build_attestation_path(input);
    let FsResponse::Bytes(raw) = fs
        .execute(FsRequest::ReadRootOwnedFile {
            path,
            max_bytes: SMOKE_RECEIPT_LIMIT,
        })
        .map_err(|_| invalid("protected main planner build attestation is unavailable"))?
    else {
        return Err(invalid(
            "protected main planner build attestation is unavailable",
        ));
    };
    let receipt = read_json(&raw)?;
    if receipt != build_attestation(input, build) {
        return Err(invalid(
            "protected build attestation does not bind the planner digest to the main build Job",
        ));
    }
    Ok(())
}

fn checked(response: K3sResponse, operation: &str) -> Result<K3sResponse, K8sError> {
    if response.exit_code != 0 {
        return Err(K8sError::CommandFailed {
            command: operation.into(),
            exit_code: response.exit_code,
            stderr: response.stderr,
        });
    }
    Ok(response)
}

fn ready_pod(pods: &Value, job_uid: &str, job_spec: &Value) -> Result<(String, String), K8sError> {
    let pods = pods["items"]
        .as_array()
        .ok_or_else(|| invalid("expected the planner smoke pod list"))?;
    let [pod] = pods.as_slice() else {
        return Err(invalid("expected one pod for the planner smoke Job"));
    };
    let owned = pod["metadata"]["ownerReferences"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|owner| {
            owner["kind"] == "Job" && owner["uid"] == job_uid && owner["controller"] == true
        });
    if !owned || pod["status"]["phase"] != "Succeeded" {
        return Err(invalid(
            "planner smoke pod is not a completed child of its Job",
        ));
    }
    let spec = &pod["spec"];
    if [
        "containers",
        "initContainers",
        "volumes",
        "securityContext",
        "nodeSelector",
        "automountServiceAccountToken",
        "restartPolicy",
    ]
    .into_iter()
    .any(|field| spec[field] != job_spec[field])
        || spec["hostNetwork"] == true
        || spec["hostPID"] == true
        || spec["hostIPC"] == true
    {
        return Err(invalid(
            "completed planner pod did not run the issued Job template",
        ));
    }
    let name = pod["metadata"]["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| invalid("planner smoke pod name is missing"))?;
    let uid = pod["metadata"]["uid"]
        .as_str()
        .filter(|uid| !uid.is_empty())
        .ok_or_else(|| invalid("planner smoke pod UID is missing"))?;
    Ok((name.into(), uid.into()))
}

fn check_plan(raw: &[u8]) -> Result<(), K8sError> {
    let response = read_json(raw)?;
    let payload = &response["payload"];
    let expected_plan = serde_json::to_value(plan_pipeline(PipelineScope::Main))
        .map_err(|_| invalid("could not encode the declared main plan"))?;
    if response["destination"] != "ci.pipeline.plan"
        || response["contract_version"] != 1
        || response["request_id"] != "runtime-smoke"
        || payload["kind"] != "pipeline_planned"
        || payload["plan"] != expected_plan
    {
        return Err(invalid("planner smoke returned an incorrect main plan"));
    }
    Ok(())
}

fn observe(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    namespace: &str,
    release: &str,
    input: &Input,
    image: &str,
) -> Result<(String, String), K8sError> {
    let target = format!("job/{release}");
    checked(
        k3s.execute(K3sRequest::KubectlWait {
            namespace: namespace.into(),
            target: target.clone(),
            condition: "condition=Complete".into(),
            timeout_secs: 200,
        })?,
        "wait for the planner smoke Job",
    )?;
    let get = |resource, selector| {
        let response = k3s.execute(K3sRequest::KubectlGet {
            resource,
            namespace: Some(namespace.into()),
            all_namespaces: false,
            selector,
            output: Some(KubectlOutput::Json),
        })?;
        read_json(&checked(response, "inspect planner smoke resources")?.stdout)
    };
    let job = get(target.clone(), None)?;
    let metadata = &job["metadata"];
    let annotations = &metadata["annotations"];
    if annotations["forge.thedevex.com/source-commit"] != input.commit
        || annotations["forge.thedevex.com/artifact-sha256"] != input.sha256
        || annotations["forge.thedevex.com/runtime-role"] != "ci"
    {
        return Err(invalid("planner smoke Job tested a different artifact"));
    }
    let spec = &job["spec"]["template"]["spec"];
    let init = spec["initContainers"]
        .as_array()
        .ok_or_else(|| invalid("missing planner init containers"))?;
    let apps = spec["containers"]
        .as_array()
        .ok_or_else(|| invalid("missing planner app container"))?;
    let expected = [
        "copy-binary",
        "verify-binary",
        "planner",
        "without-token",
        "plan",
    ];
    if init.len() != 4
        || apps.len() != 1
        || !init
            .iter()
            .chain(apps)
            .zip(expected)
            .all(|(container, name)| {
                container["name"] == name
                    && container["image"] == image
                    && container["securityContext"]["allowPrivilegeEscalation"] == false
                    && container["securityContext"]["readOnlyRootFilesystem"] == true
            })
        || init[2]["command"]
            != serde_json::json!([
                "/runtime/forge-ci-service",
                "--config",
                "/declaration/config.json"
            ])
        || spec["automountServiceAccountToken"] != false
        || !spec["volumes"].as_array().is_some_and(|volumes| {
            volumes.iter().any(|volume| {
                volume["name"] == "source"
                    && volume["hostPath"]["path"]
                        .as_str()
                        .is_some_and(|path| Path::new(path) == input.artifact)
                    && volume["hostPath"]["type"] == "File"
            })
        })
    {
        return Err(invalid(
            "planner smoke Job does not match the isolated workload contract",
        ));
    }
    let job_uid = metadata["uid"]
        .as_str()
        .filter(|uid| !uid.is_empty())
        .ok_or_else(|| invalid("planner smoke Job UID is missing"))?;
    let pod_identity = || {
        ready_pod(
            &get("pods".into(), Some(format!("job-name={release}")))?,
            job_uid,
            spec,
        )
    };
    let (pod_name, pod_uid) = pod_identity()?;
    let logs = |container: &str| {
        checked(
            k3s.execute(K3sRequest::WorkloadLogs {
                namespace: namespace.into(),
                release: pod_name.clone(),
                container: container.into(),
                target: WorkloadLogTarget::Pod,
                tail_lines: 10,
            })?,
            "read a completed planner smoke observation",
        )
    };
    if logs("verify-binary")?.stdout_str().trim() != "/runtime/forge-ci-service: OK"
        || logs("without-token")?.stdout_str().trim() != "401"
    {
        return Err(invalid(
            "planner smoke failed the checksum or authorization check",
        ));
    }
    check_plan(&logs("plan")?.stdout)?;
    if pod_identity()? != (pod_name, pod_uid.clone())
        || get(target, None)?["metadata"]["uid"] != job_uid
    {
        return Err(invalid(
            "planner smoke Job or pod changed while reading observations",
        ));
    }
    Ok((job_uid.into(), pod_uid))
}

fn cleanup(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    namespace: &str,
    uid: &str,
) -> Result<(), K8sError> {
    checked(
        k3s.execute(K3sRequest::DeleteRuntimeSmokeNamespace {
            namespace: namespace.into(),
            uid: uid.into(),
        })?,
        "remove the original planner smoke namespace",
    )?;
    checked(
        k3s.execute(K3sRequest::KubectlWait {
            namespace: namespace.into(),
            target: format!("namespace/{namespace}"),
            condition: "delete".into(),
            timeout_secs: 180,
        })?,
        "wait for planner smoke namespace removal",
    )?;
    let response = k3s.execute(K3sRequest::KubectlGet {
        resource: format!("namespace/{namespace}"),
        namespace: None,
        all_namespaces: false,
        selector: None,
        output: Some(KubectlOutput::Json),
    })?;
    if response.exit_code == 0 || !response.stderr.contains("(NotFound)") {
        return Err(invalid(
            "planner smoke namespace cleanup remains unconfirmed",
        ));
    }
    Ok(())
}

fn install(
    fs: &dyn FsOps,
    helm: &impl IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
    namespace: &str,
    release: &str,
    values: BTreeMap<String, String>,
) -> Result<(), K8sError> {
    let FsResponse::Path(staged) = fs.execute(FsRequest::CreateTempDir {
        parent: Some(SMOKE_RESULTS_ROOT.into()),
        prefix: "forge-ci-smoke-chart".into(),
    })?
    else {
        return Err(invalid("could not stage the approved planner chart"));
    };
    let deploy = || -> Result<(), K8sError> {
        for (name, bytes) in CHART_FILES {
            let path = staged.join(name);
            fs.write_bytes(path.clone(), bytes.to_vec())?;
            if fs.execute(FsRequest::ReadRootOwnedFile {
                path,
                max_bytes: bytes.len(),
            })? != FsResponse::Bytes(bytes.to_vec())
            {
                return Err(invalid("could not confirm the protected planner chart"));
            }
        }
        for dry_run in [true, false] {
            let response = helm.execute(HelmRequest::RuntimeSmokeUpgrade {
                release: release.into(),
                chart_dir: staged.clone(),
                namespace: namespace.into(),
                values: values.clone(),
                dry_run,
            })?;
            if response.exit_code != 0 {
                return Err(K8sError::CommandFailed {
                    command: "apply the protected planner smoke chart".into(),
                    exit_code: response.exit_code,
                    stderr: response.stderr,
                });
            }
        }
        Ok(())
    };
    let result = deploy();
    fs.execute(FsRequest::RemoveDirAll(staged))?;
    result
}

fn allocate_namespace(fs: &dyn FsOps, release: &str) -> Result<String, K8sError> {
    let FsResponse::Path(staged) = fs.execute(FsRequest::CreateTempDir {
        parent: Some(SMOKE_RESULTS_ROOT.into()),
        prefix: "forge-ci-fixture-identity".into(),
    })?
    else {
        return Err(invalid(
            "could not allocate a fresh planner smoke namespace",
        ));
    };
    let digest = format!(
        "{:x}",
        Sha256::digest(staged.as_os_str().as_encoded_bytes())
    );
    fs.execute(FsRequest::RemoveDirAll(staged))?;
    Ok(format!("{release}-{}-fixture", &digest[..8]))
}

/// Run the role smoke under Forge coordination, then publish the protected receipt.
pub(crate) fn run<H>(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    helm: H,
    config: &K8sConfig,
    request: VerifyInput,
) -> Result<VerifiedSmoke, K8sError>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    let input = &request.artifact;
    if input.role != RuntimeRole::Ci {
        return Err(invalid("the planner smoke requires the ci runtime role"));
    }
    validate_artifact(input)?;
    let kubeconfig =
        config.k3s.kubeconfig_path.as_ref().ok_or_else(|| {
            invalid("the planner smoke requires an explicit protected kubeconfig")
        })?;
    if config.k3s.kubeconfig_path != config.helm.kubeconfig_path
        || config.k3s.context_name != config.helm.kube_context
    {
        return Err(invalid(
            "the smoke requires Helm and K3s to use the same explicit kubeconfig and context",
        ));
    }
    let FsResponse::Bytes(_) = fs.execute(FsRequest::ReadRootOwnedFile {
        path: kubeconfig.clone(),
        max_bytes: 128 * 1024,
    })?
    else {
        return Err(invalid("the protected kubeconfig is unavailable"));
    };
    require_current_main(k3s, &input.commit)?;
    let verified = require_main_verification(fs, &request.action_id, &input.commit)?;
    let build = completed_build(k3s, input)?;
    provenance::require_approved_image(&build.image)?;
    let attestation = build_attestation_path(input);
    let needs_build = !fs.exists(attestation.clone())?;
    let bundle = if needs_build {
        Some((
            provenance::bundle(fs, &request.action_id, &verified)?,
            provenance::registry(k3s)?,
        ))
    } else {
        require_attested_build(fs, input, &build)?;
        None
    };
    verify(fs, &input.artifact, &input.sha256)?;
    let release = format!("forge-ci-smoke-{}", &input.commit[..8]);
    let namespace = allocate_namespace(fs, &release)?;
    let created = checked(
        k3s.execute(K3sRequest::CreateRuntimeSmokeNamespace {
            namespace: namespace.clone(),
        })?,
        &format!("create the planner smoke namespace {namespace}"),
    )?;
    let resource = read_json(&created.stdout)?;
    let uid = resource["metadata"]["uid"]
        .as_str()
        .filter(|uid| canonical_action_id(uid) && resource["metadata"]["name"] == namespace)
        .ok_or_else(|| invalid("creation did not identify the planner smoke namespace"))?;
    let result = (|| {
        if let Some((bundle, registry)) = bundle {
            install(
                fs,
                &helm,
                &namespace,
                &release,
                bundle.values(input, &build.image, &registry),
            )?;
            provenance::verify_rebuild(
                k3s,
                &namespace,
                &release,
                input,
                &build.image,
                &bundle.sha256,
            )?;
        }
        install(
            fs,
            &helm,
            &namespace,
            &release,
            [
                ("role".into(), "ci".into()),
                ("sourceCommit".into(), input.commit.clone()),
                ("sha256".into(), input.sha256.clone()),
                (
                    "artifact".into(),
                    input.artifact.to_string_lossy().into_owned(),
                ),
                ("image".into(), build.image.clone()),
            ]
            .into(),
        )?;
        observe(k3s, &namespace, &release, input, &build.image)
    })();
    cleanup(k3s, &namespace, uid)?;
    let (smoke_job_uid, smoke_pod_uid) = result?;
    require_current_main(k3s, &input.commit)?;
    verify(fs, &input.artifact, &input.sha256)?;
    if needs_build {
        fs.execute(FsRequest::PublishProtectedReport {
            path: attestation,
            bytes: serde_json::to_vec(&build_attestation(input, &build))
                .map_err(|_| invalid("could not encode the protected build attestation"))?,
            max_bytes: SMOKE_RECEIPT_LIMIT,
        })?;
    }
    require_attested_build(fs, input, &build)?;
    let evidence = SmokeEvidence {
        version: 1,
        source_ref: "refs/heads/main".into(),
        source_commit: input.commit.clone(),
        role: input.role.name().into(),
        artifact: SmokeArtifact {
            path: format!("bin/{}", input.role.binary()),
            sha256: input.sha256.clone(),
        },
        status: SmokeStatus::Passed,
        cleanup_confirmed: true,
    };
    let bytes = serde_json::to_vec_pretty(&evidence)
        .map_err(|_| invalid("could not encode the planner smoke receipt"))?;
    let path = smoke_receipt_path(input);
    if !fs.exists(path.clone())? {
        fs.execute(FsRequest::PublishProtectedReport {
            path,
            bytes,
            max_bytes: SMOKE_RECEIPT_LIMIT,
        })?;
    }
    require_smoke(fs, input)?;
    Ok(VerifiedSmoke {
        source_commit: input.commit.clone(),
        artifact_sha256: input.sha256.clone(),
        main_action_id: request.action_id,
        build_job_uid: build.uid,
        smoke_job_uid,
        smoke_pod_uid,
        namespace,
        cleanup_confirmed: true,
    })
}

#[cfg(test)]
#[path = "tests/ci_smoke.rs"]
mod tests;
