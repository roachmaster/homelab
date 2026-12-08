//! Admit a release against protected main evidence and activate its declared role.

use super::{
    ci_smoke, completed_build, require_smoke, revision, validate_artifact, verify, Input,
    RuntimeRole,
};
use crate::config::{K3sConfig, K8sConfig};
use crate::error::K8sError;
use crate::helm::tasks::{
    HelmUpgradeInstallInput, HelmUpgradeInstallReport, HelmUpgradeInstallTask,
};
use crate::mcp_release::{invalid, read_json};
use crate::port::{HelmRequest, HelmResponse, K3sRequest, K3sResponse, KubectlOutput};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_clients::process::{EnvPolicy, ProcessRequest, StdinPolicy};
use forge_core::{io_client::IoClient, task::Task};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const MAIN_REF: &str = "refs/heads/main";
const RELEASE_REF: &str = "refs/heads/release";
const REMOTE: &str = "https://github.com/roachmaster/homelab.git";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Promotion {
    pub artifact: Input,
    pub main_action: String,
    pub claim_uid: String,
    pub values: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromotionReport {
    pub commit: String,
    pub claim: String,
    pub claim_uid: String,
    pub deployment: Option<HelmUpgradeInstallReport>,
    /// Candidate-bound Helm storage revision observed for this healthy rollout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helm_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

fn read_head(response: K3sResponse, expected_ref: &str) -> Result<Option<String>, K8sError> {
    if response.exit_code != 0 {
        return Err(invalid("cannot observe the remote branch"));
    }
    let output = response.stdout_str();
    if output.is_empty() {
        return Ok(None);
    }
    let (commit, name) = output
        .trim_end_matches('\n')
        .split_once('\t')
        .ok_or_else(|| invalid("invalid remote branch observation"))?;
    if name != expected_ref || !revision(commit) {
        return Err(invalid("invalid remote branch observation"));
    }
    Ok(Some(commit.into()))
}

fn canonical_uid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

fn role_names(role: RuntimeRole) -> Result<(&'static str, &'static str), K8sError> {
    Ok(match role {
        RuntimeRole::PgProxy => ("database", "forge-pg-proxy"),
        RuntimeRole::Ci => ("cicd", "forge-ci-planner"),
        RuntimeRole::EventRelay => ("cicd", "forge-event-relay"),
        RuntimeRole::ProxyBootstrap | RuntimeRole::WorkspaceControl => {
            return Err(invalid(
                "bootstrap tools are activated by the shared image release",
            ))
        }
    })
}

pub(crate) fn promote<K, H>(
    fs: &dyn FsOps,
    k3s: &K,
    helm: H,
    config: &K8sConfig,
    request: Promotion,
) -> Result<PromotionReport, K8sError>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError> + Clone,
{
    let input = request.artifact;
    validate_artifact(&input)?;
    let (namespace, release) = role_names(input.role)?;
    if !canonical_uid(&request.claim_uid)
        || !config
            .k3s
            .allowed_namespaces
            .iter()
            .any(|name| name == namespace)
        || !config
            .helm
            .allowed_namespaces
            .iter()
            .any(|name| name == namespace)
        || config.k3s.kubeconfig_path != config.helm.kubeconfig_path
        || config.k3s.context_name != config.helm.kube_context
    {
        return Err(invalid(
            "promotion requires a role-scoped cluster and bound claim UID",
        ));
    }
    let kubeconfig = config
        .k3s
        .kubeconfig_path
        .as_ref()
        .ok_or_else(|| invalid("promotion requires an explicit protected kubeconfig"))?;
    let FsResponse::Bytes(_) = fs.execute(FsRequest::ReadRootOwnedFile {
        path: kubeconfig.clone(),
        max_bytes: 128 * 1024,
    })?
    else {
        return Err(invalid("the protected kubeconfig is unavailable"));
    };
    let claim = format!("{release}-artifacts");
    let verified = ci_smoke::require_main_verification(fs, &request.main_action, &input.commit)?;
    let host = k3s.execute(K3sRequest::Hostname)?;
    if host.exit_code != 0 || host.stdout_str().trim() != "mission-control" {
        return Err(invalid("promotion requires Mission Control"));
    }
    let main = read_head(k3s.execute(K3sRequest::RuntimeReleaseMain)?, MAIN_REF)?;
    if main.as_deref() != Some(&input.commit) {
        return Err(invalid(
            "promotion requires the tested remote main revision",
        ));
    }
    let build = completed_build(k3s, &input)?;
    if input.role == RuntimeRole::Ci {
        ci_smoke::require_planner_attestation(fs, k3s, &input, &build, &verified)?;
    } else {
        if input.role == RuntimeRole::PgProxy {
            ci_smoke::require_peer_role(fs, &verified, &input, build.peers)?;
        }
        require_smoke(fs, &input)?;
    }
    verify(fs, &input.artifact, &input.sha256)?;
    let claim_request = K3sRequest::KubectlGet {
        resource: format!("pvc/{claim}"),
        namespace: Some(namespace.into()),
        all_namespaces: false,
        selector: None,
        output: Some(KubectlOutput::Json),
    };
    let verify_claim = || {
        let result = k3s.execute(claim_request.clone())?;
        let pvc = read_json(&result.stdout)?;
        if result.exit_code != 0
            || pvc["metadata"]["name"] != claim
            || pvc["metadata"]["namespace"] != namespace
            || pvc["metadata"]["uid"] != request.claim_uid
            || !pvc["metadata"]["deletionTimestamp"].is_null()
            || pvc["status"]["phase"] != "Bound"
        {
            return Err(invalid(
                "release PVC identity or binding does not match the role",
            ));
        }
        Ok(())
    };
    verify_claim()?;
    let observed = read_head(k3s.execute(K3sRequest::RuntimeReleaseHead)?, RELEASE_REF)?;
    if let Some(ancestor) = observed.as_ref().filter(|head| *head != &input.commit) {
        let proof = k3s.execute(K3sRequest::RuntimeReleaseAncestor {
            ancestor: ancestor.clone(),
            candidate: input.commit.clone(),
        })?;
        if proof.exit_code != 0 {
            return Err(invalid(
                "release cannot advance without preserving its history",
            ));
        }
    }
    let workload_ready = || {
        let deployments = k3s.execute(K3sRequest::KubectlGet {
            resource: "deployments".into(),
            namespace: Some(namespace.into()),
            all_namespaces: false,
            selector: Some(format!("app.kubernetes.io/name={release}")),
            output: Some(KubectlOutput::Json),
        })?;
        if deployments.exit_code != 0 {
            return Err(invalid("cannot verify the current runtime deployment"));
        }
        Ok(already_activated(
            &read_json(&deployments.stdout)?,
            release,
            namespace,
            &claim,
            &input,
            &request.claim_uid,
            &build.image,
        ))
    };
    let confirm = |deployment| {
        // A successful upgrade can be followed by another release, a loss of
        // readiness or a recreated claim. Correlate all observations to this role.
        let status = helm.execute(HelmRequest::Status {
            release: release.into(),
            namespace: namespace.into(),
        })?;
        let revision = activation_revision(
            &status,
            release,
            namespace,
            &claim,
            &request.claim_uid,
            &build.image,
            &input,
        )?;
        let declaration = k3s.execute(K3sRequest::KubectlGet {
            resource: format!("configmap/{release}"),
            namespace: Some(namespace.into()),
            all_namespaces: false,
            selector: None,
            output: Some(KubectlOutput::Json),
        })?;
        let map = read_json(&declaration.stdout)?;
        if declaration.exit_code != 0
            || map["metadata"]["name"] != release
            || map["metadata"]["namespace"] != namespace
            || !map["metadata"]["deletionTimestamp"].is_null()
            || map["metadata"]["annotations"]["meta.helm.sh/release-name"] != release
            || map["metadata"]["annotations"]["meta.helm.sh/release-namespace"] != namespace
            || map["data"]["checksum"]
                != format!("{}  /opt/forge/runtime/{}", input.sha256, input.role.name())
        {
            return Err(invalid(
                "deployed role checksum does not identify the admitted artifact",
            ));
        }
        verify_claim()?;
        if read_head(k3s.execute(K3sRequest::RuntimeReleaseHead)?, RELEASE_REF)?.as_deref()
            != Some(&input.commit)
        {
            return Err(invalid("release changed during activation confirmation"));
        }
        Ok(PromotionReport {
            commit: input.commit.clone(),
            claim: claim.clone(),
            claim_uid: request.claim_uid.clone(),
            deployment,
            helm_revision: Some(revision),
            role: Some(input.role.name().into()),
        })
    };
    if observed.as_deref() == Some(&input.commit) && workload_ready()? {
        return confirm(None);
    }
    let mut release_input = HelmUpgradeInstallInput {
        release: release.into(),
        namespace: namespace.into(),
        chart_dir: "forge-runtime".into(),
        values_files: vec![request.values],
        set_values: Default::default(),
        set_string_values: [
            ("role".into(), input.role.name().into()),
            ("image".into(), build.image.clone()),
            ("release.sourceRef".into(), "refs/heads/main".into()),
            ("release.commit".into(), input.commit.clone()),
            ("release.sha256".into(), input.sha256.clone()),
            ("release.claim".into(), claim.clone()),
            ("release.claimUid".into(), request.claim_uid.clone()),
        ]
        .into(),
        dry_run: true,
        atomic: false,
        wait: false,
        timeout_secs: 180,
        create_namespace: false,
    };
    HelmUpgradeInstallTask::new(config.helm.clone(), helm.clone()).run(release_input.clone())?;
    if observed.as_deref() != Some(&input.commit) {
        let result = k3s.execute(K3sRequest::RuntimeReleaseAdvance {
            commit: input.commit.clone(),
        });
        // A lost push receipt must be reconciled against the remote ref.
        let head = read_head(k3s.execute(K3sRequest::RuntimeReleaseHead)?, RELEASE_REF)?;
        if head.as_deref() != Some(&input.commit) {
            result?;
            return Err(invalid(
                "the remote release branch did not reach the admitted revision",
            ));
        }
    }
    let mut helm_config = config.helm.clone();
    helm_config.require_dry_run_preflight = true;
    release_input.dry_run = false;
    release_input.atomic = true;
    release_input.wait = true;
    let deployment = HelmUpgradeInstallTask::new(helm_config, helm.clone()).run_guarded(
        release_input,
        || {
            let head = read_head(k3s.execute(K3sRequest::RuntimeReleaseHead)?, RELEASE_REF)?;
            if head.as_deref() != Some(&input.commit) {
                return Err(invalid("release advanced during activation preflight"));
            }
            verify_claim()
        },
    )?;
    if !workload_ready()? {
        return Err(invalid(&format!(
            "deployment readiness was not confirmed for {} at {}",
            input.role.name(),
            input.commit
        )));
    }
    confirm(Some(deployment))
}

/// Read identity and revision together from the same deployed Helm record.
fn activation_revision(
    response: &HelmResponse,
    release: &str,
    namespace: &str,
    claim: &str,
    uid: &str,
    image: &str,
    input: &Input,
) -> Result<u64, K8sError> {
    if response.exit_code != 0 {
        return Err(invalid("cannot observe the Helm activation revision"));
    }
    let status: serde_json::Value = serde_json::from_str(&response.stdout)
        .map_err(|_| invalid("invalid Helm activation observation"))?;
    let values = &status["config"];
    let artifact = &values["release"];
    let revision = status["version"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or_else(|| invalid("invalid Helm activation revision"))?;
    if status["info"]["status"] != "deployed"
        || status["name"] != release
        || status["namespace"] != namespace
        || values["image"] != image
        || values["role"] != input.role.name()
        || artifact["sourceRef"] != MAIN_REF
        || artifact["commit"] != input.commit
        || artifact["claim"] != claim
        || artifact["claimUid"] != uid
        || artifact["sha256"] != input.sha256
    {
        return Err(invalid(
            "Helm activation identity or deployed status differs from the admitted role",
        ));
    }
    Ok(revision)
}

fn already_activated(
    deployments: &serde_json::Value,
    release: &str,
    namespace: &str,
    claim: &str,
    input: &Input,
    uid: &str,
    image: &str,
) -> bool {
    deployments["items"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            let proof = &item["spec"]["template"]["metadata"]["annotations"];
            let mounts_claim = item["spec"]["template"]["spec"]["volumes"]
                .as_array()
                .is_some_and(|volumes| {
                    volumes.iter().any(|volume| {
                        volume["name"] == "release"
                            && volume["persistentVolumeClaim"]["claimName"] == claim
                            && volume["persistentVolumeClaim"]["readOnly"] == true
                    })
                });
            mounts_claim
                && super::activation::consumes_verified_copy(
                    &item["spec"]["template"]["spec"],
                    release,
                    image,
                    input,
                )
                && item["metadata"]["name"] == release
                && item["metadata"]["namespace"] == namespace
                && item["metadata"]["annotations"]["meta.helm.sh/release-namespace"] == namespace
                && item["metadata"]["deletionTimestamp"].is_null()
                && item["metadata"]["annotations"]["meta.helm.sh/release-name"] == release
                && proof["forge.thedevex.com/release-commit"] == input.commit
                && proof["forge.thedevex.com/release-sha256"] == input.sha256
                && proof["forge.thedevex.com/release-claim-uid"] == uid
                && item["metadata"]["generation"]
                    .as_i64()
                    .is_some_and(|generation| item["status"]["observedGeneration"] == generation)
                && item["status"]["availableReplicas"] == 1
                && item["status"]["readyReplicas"] == 1
                && item["status"]["updatedReplicas"] == 1
                && item["status"]["replicas"] == 1
        })
    })
}

pub(crate) fn git_request(
    config: &K3sConfig,
    request: &K3sRequest,
) -> Result<ProcessRequest, K8sError> {
    let mut argv = [
        "/usr/bin/sudo",
        "-n",
        "-u",
        "lrocha",
        "--",
        "/usr/bin/git",
        "-C",
        "/home/lrocha/repos/homelab",
        "-c",
        "core.hooksPath=/dev/null",
    ]
    .map(str::to_owned)
    .to_vec();
    match request {
        K3sRequest::RuntimeReleaseMain | K3sRequest::RuntimeReleaseHead => {
            let reference = if matches!(request, K3sRequest::RuntimeReleaseMain) {
                MAIN_REF
            } else {
                RELEASE_REF
            };
            argv.extend(["ls-remote", "--refs", REMOTE, reference].map(str::to_owned));
        }
        K3sRequest::RuntimeReleaseAncestor {
            ancestor,
            candidate,
        } if revision(ancestor) && revision(candidate) => {
            argv.extend([
                "merge-base".into(),
                "--is-ancestor".into(),
                ancestor.clone(),
                candidate.clone(),
            ]);
        }
        K3sRequest::RuntimeReleaseAdvance { commit } if revision(commit) => {
            argv.extend([
                "push".into(),
                "--porcelain".into(),
                REMOTE.into(),
                format!("{commit}:{RELEASE_REF}"),
            ]);
        }
        _ => return Err(invalid("invalid release branch operation")),
    }
    let mut request = crate::k3s::args::bounded_process(config, argv, StdinPolicy::Null);
    request.env = EnvPolicy::Cleared {
        retain: vec![],
        set: [("GIT_TERMINAL_PROMPT".into(), "0".into())].into(),
    };
    Ok(request)
}

#[cfg(test)]
#[path = "tests/promotion.rs"]
mod tests;
