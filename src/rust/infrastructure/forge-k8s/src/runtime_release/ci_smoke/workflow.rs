//! Isolated CI planner smoke: verify the protected main action, install, observe, and record.

use super::super::{
    completed_build, require_current_main, validate_artifact, verify, CompletedBuild, Input,
    RuntimeRole, SMOKE_RECEIPT_LIMIT, SMOKE_RESULTS_ROOT,
};
use super::issued_job::IssuedJob;
use super::provenance;
use crate::config::K8sConfig;
use crate::error::K8sError;
use crate::mcp_release::{invalid, read_json};
use crate::port::{
    HelmRequest, HelmResponse, K3sRequest, K3sResponse, KubectlOutput, WorkloadLogTarget,
};
use forge_ci_common::native_policy::verify_main_release_receipt;
use forge_ci_common::pipeline_policy::{plan_pipeline, PipelineScope};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CHART_FILES: [(&str, &[u8]); 3] = [
    (
        "Chart.yaml",
        include_bytes!("../../../../../../resources/deploy/k8s/charts/forge-runtime-smoke/Chart.yaml"),
    ),
    (
        "templates/ci.yaml",
        include_bytes!("../../../../../../resources/deploy/k8s/charts/forge-runtime-smoke/templates/ci.yaml"),
    ),
    (
        "templates/ci-build.yaml",
        include_bytes!(
            "../../../../../../resources/deploy/k8s/charts/forge-runtime-smoke/templates/ci-build.yaml"
        ),
    ),
];

// Retained template bytes preserve historical attestation fingerprints and
// replay the chart that actually produced single-root evidence.
fn chart_files(peers: bool, canonical_paths: bool) -> [(&'static str, &'static [u8]); 3] {
    let mut files = CHART_FILES;
    if !peers {
        files[2].1 = include_bytes!("../../../../../../resources/deploy/k8s/charts/forge-runtime-smoke/files/archived-ci-build-v1.yaml");
    } else if !canonical_paths {
        files[2].1 = include_bytes!("../../../../../../resources/deploy/k8s/charts/forge-runtime-smoke/files/archived-ci-build-peer-v2.yaml");
    }
    files
}

/// Exact planner binary and the protected main verification action for its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyInput {
    pub artifact: Input,
    pub action_id: String,
}

/// Job and pod identities observed before the disposable namespace was removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedSmoke {
    pub(super) source_commit: String,
    pub(super) artifact_sha256: String,
    pub(super) main_action_id: String,
    pub(super) build_job_uid: String,
    pub(super) smoke_job_uid: String,
    pub(super) smoke_pod_uid: String,
    pub(super) namespace: String,
    pub(super) cleanup_confirmed: bool,
}

pub(super) fn canonical_action_id(action: &str) -> bool {
    action.len() == 36
        && action.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

/// Validated receipt and digest of the exact protected bytes read for this action.
pub(in crate::runtime_release) struct MainVerification {
    pub(super) receipt: Value,
    pub(super) action_id: String,
    pub(super) sha256: String,
}

pub(in crate::runtime_release) fn require_main_verification(
    fs: &dyn FsOps,
    action_id: &str,
    commit: &str,
) -> Result<MainVerification, K8sError> {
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
    verify_main_release_receipt(&receipt, action_id, commit).map_err(|reason| invalid(&reason))?;
    Ok(MainVerification {
        receipt,
        action_id: action_id.to_owned(),
        sha256: format!("{:x}", Sha256::digest(&raw)),
    })
}

/// A commit may have multiple successful verification actions and rebuilds.
pub(super) struct BuildAttestation {
    pub(super) fingerprint: String,
    pub(super) path: PathBuf,
    pub(super) expected: Value,
    pub(super) namespace_prefix: String,
}

impl BuildAttestation {
    pub(super) fn new(
        input: &Input,
        build: &CompletedBuild,
        main: &MainVerification,
        bundle_sha256: &str,
        registry_sha256: &str,
    ) -> Self {
        let receipt = &main.receipt;
        let action = &main.action_id;
        let mut policy = Sha256::new();
        for (name, bytes) in chart_files(build.peers, build.canonical_paths) {
            policy.update(name.as_bytes());
            policy.update([0]);
            policy.update(format!("{:x}", Sha256::digest(bytes)).as_bytes());
        }
        let policy = format!("{:x}", policy.finalize());
        let identity = serde_json::json!([
            policy,
            main.sha256,
            bundle_sha256,
            registry_sha256,
            build.uid,
            build.image,
            input.sha256
        ]);
        let fingerprint = format!("{:x}", Sha256::digest(identity.to_string().as_bytes()));
        Self {
            namespace_prefix: format!(
                "forge-ci-smoke-{}-",
                input.commit.chars().take(8).collect::<String>()
            ),
            path: Path::new(SMOKE_RESULTS_ROOT).join(format!(
                "{}.{action}.{fingerprint}.ci-build-v4.json",
                input.commit
            )),
            fingerprint,
            expected: serde_json::json!({
                "version": 4, "source_ref": "refs/heads/main", "source_commit": input.commit,
                "source_tree": receipt["candidate_tree"], "action_id": action,
                "chart_sha256":policy, "main_receipt_sha256": main.sha256, "request_sha256": receipt["request_sha256"],
                "bundle_sha256": bundle_sha256, "registry_sha256": registry_sha256,
                "build_uid": build.uid, "role": input.role.name(), "image": build.image,
                "artifact_sha256": input.sha256
            }),
        }
    }

    fn smoke_record(
        &self,
        rebuild: &(String, String),
        job: &str,
        pod: &str,
        namespace: &str,
        namespace_uid: &str,
    ) -> Value {
        serde_json::json!({"identity": self.expected, "status":"passed", "cleanup_confirmed":true,
            "rebuild_job_uid":rebuild.0,"rebuild_pod_uid":rebuild.1,"namespace_uid":namespace_uid,
            "smoke_job_uid":job, "smoke_pod_uid":pod, "namespace":namespace})
    }

    pub(super) fn confirm(&self, fs: &dyn FsOps) -> Result<(), K8sError> {
        let FsResponse::Bytes(raw) = fs
            .execute(FsRequest::ReadConfirmedProtectedReport {
                path: self.path.clone(),
                max_bytes: SMOKE_RECEIPT_LIMIT,
            })
            .map_err(|_| invalid("protected main planner build attestation is unavailable"))?
        else {
            return Err(invalid(
                "protected main planner build attestation is unavailable",
            ));
        };
        self.validate_record(&read_json(&raw)?)
    }

    fn validate_record(&self, record: &Value) -> Result<(), K8sError> {
        let valid_namespace = record["namespace"]
            .as_str()
            .and_then(|name| name.strip_prefix(&self.namespace_prefix))
            .and_then(|name| name.strip_suffix("-fixture"))
            .is_some_and(|suffix| {
                suffix.len() == 8
                    && suffix
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
        if record["identity"] != self.expected
            || record["status"] != "passed"
            || record["cleanup_confirmed"] != true
            || ![
                "smoke_job_uid",
                "smoke_pod_uid",
                "rebuild_job_uid",
                "rebuild_pod_uid",
                "namespace_uid",
            ]
            .iter()
            .all(|key| record[key].as_str().is_some_and(canonical_action_id))
            || [
                "smoke_job_uid",
                "smoke_pod_uid",
                "rebuild_job_uid",
                "rebuild_pod_uid",
                "namespace_uid",
            ]
            .iter()
            .filter_map(|key| record[key].as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
                != 5
            || !valid_namespace
        {
            return Err(invalid("planner build attestation differs from the protected verification or rebuild inputs"));
        }
        Ok(())
    }
}

pub(in crate::runtime_release) fn require_planner_attestation(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    input: &Input,
    build: &CompletedBuild,
    verified: &MainVerification,
) -> Result<String, K8sError> {
    provenance::require_role_input(fs, verified, input)?;
    if build.peers != (verified.receipt["release_build_inputs"]["schema_version"] == 2) {
        return Err(invalid(
            "runtime build workspace differs from protected inventory",
        ));
    }
    provenance::require_approved_image(&build.image)?;
    let bundle = provenance::bundle(fs, &verified.receipt)?;
    let registry = provenance::registry(k3s)?;
    let proof = BuildAttestation::new(input, build, verified, &bundle.sha256, &registry.sha256);
    proof.confirm(fs)?;
    Ok(proof.fingerprint)
}

pub(super) fn checked(response: K3sResponse, operation: &str) -> Result<K3sResponse, K8sError> {
    if response.exit_code != 0 {
        return Err(K8sError::CommandFailed {
            command: operation.into(),
            exit_code: response.exit_code,
            stderr: response.stderr,
        });
    }
    Ok(response)
}

pub(super) fn ready_pod(
    pods: &Value,
    job_uid: &str,
    job_spec: &Value,
) -> Result<(String, String), K8sError> {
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
        || spec["shareProcessNamespace"] == true
        || !spec["ephemeralContainers"].is_null()
            && spec["ephemeralContainers"] != serde_json::json!([])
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

pub(super) fn check_plan(raw: &[u8]) -> Result<(), K8sError> {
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

pub(super) fn observe(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    namespace: &str,
    release: &str,
    input: &Input,
    image: &str,
    issued: &IssuedJob,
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
    issued.confirm(&job, namespace)?;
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
        "observed-binary-digest",
        "planner",
        "without-token",
        "plan",
    ];
    if init.len() != 5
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
        || init[3]["command"]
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
        || logs("observed-binary-digest")?.stdout
            != format!("{}  /runtime/forge-ci-service\n", input.sha256).as_bytes()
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

pub(super) fn cleanup(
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

pub(super) fn install(
    fs: &dyn FsOps,
    helm: &impl IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
    namespace: &str,
    release: &str,
    values: BTreeMap<String, String>,
    canonical_paths: bool,
) -> Result<IssuedJob, K8sError> {
    let FsResponse::Path(staged) = fs.execute(FsRequest::CreateTempDir {
        parent: Some(SMOKE_RESULTS_ROOT.into()),
        prefix: "forge-ci-smoke-chart".into(),
    })?
    else {
        return Err(invalid("could not stage the approved planner chart"));
    };
    let deploy = || -> Result<IssuedJob, K8sError> {
        for (name, bytes) in chart_files(
            values.get("workspaceLayout").is_some_and(|v| v == "peers"),
            canonical_paths,
        ) {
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
        let rendered = helm.execute(HelmRequest::RuntimeSmokeTemplate {
            release: release.into(),
            chart_dir: staged.clone(),
            namespace: namespace.into(),
            values: values.clone(),
        })?;
        if rendered.exit_code != 0 {
            return Err(invalid("could not render the approved planner chart"));
        }
        let name = if values.get("role").is_some_and(|v| v == "ci-build") {
            format!("{release}-build")
        } else {
            release.to_owned()
        };
        let issued = IssuedJob::from_manifest(&rendered.stdout, &name)?;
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
        Ok(issued)
    };
    let result = deploy();
    fs.execute(FsRequest::RemoveDirAll(staged))?;
    result
}

pub(super) fn allocate_namespace(fs: &dyn FsOps, release: &str) -> Result<String, K8sError> {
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
    provenance::require_role_input(fs, &verified, input)?;
    let build = completed_build(k3s, input)?;
    if build.peers != (verified.receipt["release_build_inputs"]["schema_version"] == 2) {
        return Err(invalid(
            "runtime build workspace differs from protected inventory",
        ));
    }
    provenance::require_approved_image(&build.image)?;
    let bundle = provenance::bundle(fs, &verified.receipt)?;
    let registry = provenance::registry(k3s)?;
    let attestation =
        BuildAttestation::new(input, &build, &verified, &bundle.sha256, &registry.sha256);
    let needs_build = !fs.exists(attestation.path.clone())?;
    if !needs_build {
        attestation.confirm(fs)?;
    }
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
        let rebuild = if needs_build {
            let issued = install(
                fs,
                &helm,
                &namespace,
                &release,
                bundle.values(input, &build.image, &registry),
                build.canonical_paths,
            )?;
            Some(provenance::verify_rebuild(
                k3s,
                &namespace,
                &release,
                input,
                &build.image,
                &bundle.sha256,
                &registry.sha256,
                &build,
                &issued,
            )?)
        } else {
            None
        };
        let smoke = install(
            fs,
            &helm,
            &namespace,
            &release,
            [
                ("role".into(), "ci".into()),
                (
                    "workspaceLayout".into(),
                    if build.peers { "peers" } else { "single" }.into(),
                ),
                ("sourceCommit".into(), input.commit.clone()),
                ("sha256".into(), input.sha256.clone()),
                (
                    "artifact".into(),
                    input.artifact.to_string_lossy().into_owned(),
                ),
                ("image".into(), build.image.clone()),
            ]
            .into(),
            build.canonical_paths,
        )?;
        let (job, pod) = observe(k3s, &namespace, &release, input, &build.image, &smoke)?;
        Ok::<_, K8sError>((rebuild, job, pod))
    })();
    cleanup(k3s, &namespace, uid)?;
    let (rebuild, smoke_job_uid, smoke_pod_uid) = result?;
    require_current_main(k3s, &input.commit)?;
    verify(fs, &input.artifact, &input.sha256)?;
    if require_main_verification(fs, &request.action_id, &input.commit)?.sha256 != verified.sha256 {
        return Err(invalid(
            "protected main verification changed during planner smoke",
        ));
    }
    if let Some(rebuild) = rebuild {
        let record =
            attestation.smoke_record(&rebuild, &smoke_job_uid, &smoke_pod_uid, &namespace, uid);
        attestation.validate_record(&record)?;
        let published = fs.execute(FsRequest::PublishProtectedReport {
            path: attestation.path.clone(),
            bytes: serde_json::to_vec(&record)
                .map_err(|_| invalid("could not encode the protected build attestation"))?,
            max_bytes: SMOKE_RECEIPT_LIMIT,
        });
        if let Err(error) = published {
            attestation.confirm(fs).map_err(|_| error)?;
        }
    }
    attestation.confirm(fs)?;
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
