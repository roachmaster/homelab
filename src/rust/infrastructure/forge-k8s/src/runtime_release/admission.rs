//! Admit a locally verified main role build without changing the active host selector.

use super::ci_smoke;
use crate::error::K8sError;
use crate::mcp_release::{invalid, read_json, small_file};
use crate::port::{K3sRequest, K3sResponse, KubectlOutput};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const ROOT: &str = "/opt/homelab-forge/releases";
pub(crate) const SMOKE_RESULTS_ROOT: &str = "/var/lib/forge-provisioning/delivery-ci-results";
pub(super) const SMOKE_RECEIPT_LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RuntimeRole {
    #[default]
    PgProxy,
    Ci,
    EventRelay,
    ProxyBootstrap,
    WorkspaceControl,
}

impl RuntimeRole {
    pub const fn name(self) -> &'static str {
        match self {
            Self::PgProxy => "pg-proxy",
            Self::Ci => "ci",
            Self::EventRelay => "event-relay",
            Self::ProxyBootstrap => "proxy-bootstrap",
            Self::WorkspaceControl => "workspace-control",
        }
    }

    pub(crate) const fn binary(self) -> &'static str {
        match self {
            Self::PgProxy => "forge-pg-proxy",
            Self::Ci => "forge-ci-service",
            Self::EventRelay => "forge-event-relay",
            Self::ProxyBootstrap => "forge-proxy-bootstrap",
            Self::WorkspaceControl => "forge-workspace-control",
        }
    }

    const fn package(self) -> &'static str {
        match self {
            Self::PgProxy => "forge-postgres",
            Self::Ci => "forge-ci",
            Self::EventRelay => "forge-postgres",
            Self::ProxyBootstrap => "forge-k8s",
            Self::WorkspaceControl => "forge-host",
        }
    }

    fn job(self, commit: &str) -> String {
        match self {
            Self::PgProxy => format!("job/forge-proxy-main-build-{commit}"),
            Self::Ci => format!("job/forge-ci-main-build-{commit}"),
            Self::EventRelay => format!("job/forge-relay-build-{commit}"),
            Self::ProxyBootstrap => format!("job/forge-boot-build-{commit}"),
            Self::WorkspaceControl => format!("job/forge-control-build-{commit}"),
        }
    }
}

impl std::str::FromStr for RuntimeRole {
    type Err = K8sError;

    fn from_str(role: &str) -> Result<Self, Self::Err> {
        match role {
            "pg-proxy" => Ok(Self::PgProxy),
            "ci" => Ok(Self::Ci),
            "event-relay" => Ok(Self::EventRelay),
            "proxy-bootstrap" => Ok(Self::ProxyBootstrap),
            "workspace-control" => Ok(Self::WorkspaceControl),
            _ => Err(invalid("unsupported Forge runtime release role")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub role: RuntimeRole,
    pub artifact: PathBuf,
    pub commit: String,
    pub sha256: String,
}

/// Node staging admission for a declared service artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageInput {
    pub artifact: Input,
    /// CI artifacts require their protected main verification action.
    pub main_action: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    source_ref: String,
    commit: String,
    sha256: String,
    binary_path: PathBuf,
    build_uid: String,
}

/// Protected verifier wire format. A build Job and the release caller
/// have no authority to provide or override this evidence.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SmokeEvidence {
    version: u32,
    source_ref: String,
    source_commit: String,
    role: String,
    artifact: SmokeArtifact,
    status: SmokeStatus,
    cleanup_confirmed: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SmokeArtifact {
    path: String,
    sha256: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum SmokeStatus {
    Passed,
    Failed,
}

pub(super) fn require_smoke(fs: &dyn FsOps, input: &Input) -> Result<(), K8sError> {
    let digest = approved_smoke_digest(fs, &input.commit, input.role.name(), input.role.binary())?;
    if digest != input.sha256 {
        return Err(invalid(
            "runtime smoke receipt does not prove this artifact and cleanup",
        ));
    }
    Ok(())
}

/// Read a protected receipt for one role's ELF at the requested main revision.
/// Role and binary names are supplied only by typed production callers.
pub(crate) fn approved_smoke_digest(
    fs: &dyn FsOps,
    commit: &str,
    role: &str,
    binary: &str,
) -> Result<String, K8sError> {
    let path = Path::new(SMOKE_RESULTS_ROOT).join(format!("{commit}.{role}-smoke.json"));
    let FsResponse::Bytes(raw) = fs
        .execute(FsRequest::ReadConfirmedProtectedReport {
            path,
            max_bytes: SMOKE_RECEIPT_LIMIT,
        })
        .map_err(|_| invalid("passing runtime smoke receipt is unavailable"))?
    else {
        return Err(invalid("passing runtime smoke receipt is unavailable"));
    };
    let evidence: SmokeEvidence =
        serde_json::from_slice(&raw).map_err(|_| invalid("runtime smoke receipt is malformed"))?;
    if evidence.version != 1
        || evidence.source_ref != "refs/heads/main"
        || evidence.source_commit != commit
        || evidence.role != role
        || evidence.artifact.path != format!("bin/{binary}")
        || !crate::base_image::sha256_digest(&format!("sha256:{}", evidence.artifact.sha256))
        || evidence.status != SmokeStatus::Passed
        || !evidence.cleanup_confirmed
    {
        return Err(invalid(
            "runtime smoke receipt does not prove this artifact and cleanup",
        ));
    }
    Ok(evidence.artifact.sha256)
}

pub(super) fn verify(fs: &dyn FsOps, path: &Path, expected: &str) -> Result<(), K8sError> {
    let bytes = small_file(fs, path, 128 * 1024 * 1024)?;
    if !bytes.starts_with(b"\x7fELF") || format!("{:x}", Sha256::digest(&bytes)) != expected {
        return Err(invalid("main runtime ELF checksum mismatch"));
    }
    Ok(())
}

pub(super) const PEER_SOURCE: &str = "/mnt/data/forge-homelab/ci-work/active/source";
const PEER_SCRATCH: &str = "/mnt/data/forge-homelab/ci-work/active/scratch";
const PEER_TARGET: &str = "/mnt/data/forge-homelab/ci-work/active/scratch/target";
const PEER_CARGO: &str = "/mnt/data/forge-homelab/ci-work/active/scratch/cargo-home";

pub(super) struct CompletedBuild {
    pub(super) canonical_paths: bool,
    pub(super) peers: bool,
    pub(super) uid: String,
    pub(super) image: String,
}

fn validate_canonical_builder(
    spec: &serde_json::Value,
    input: &Input,
    peers: bool,
) -> Result<(), K8sError> {
    let suffix = format!("/output/target/release/{}", input.role.binary());
    let name = input
        .artifact
        .to_str()
        .and_then(|path| path.strip_prefix("/mnt/data/homelab-build/"))
        .and_then(|path| path.strip_suffix(&suffix))
        .filter(|name| {
            name.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        })
        .ok_or_else(|| invalid("peer artifact is outside the provisioned build directory"))?;
    let root = format!("/mnt/data/homelab-build/{name}");
    let expected_volumes = serde_json::json!([
        {"name":"source","hostPath":{"path":format!("{root}/source"),"type":"Directory"}},
        {"name":"output","hostPath":{"path":format!("{root}/output"),"type":"Directory"}}
    ]);
    let container = &spec["containers"][0];
    let expected_mounts = serde_json::json!([
        {"name":"source","mountPath":PEER_SOURCE,"readOnly":true},
        {"name":"output","mountPath":PEER_SCRATCH},
        {"name":"output","mountPath":PEER_CARGO,"subPath":"cargo"}
    ]);
    let expected_env = serde_json::json!([
        {"name":"CARGO_HOME","value":PEER_CARGO},
        {"name":"CARGO_TARGET_DIR","value":PEER_TARGET},
        {"name":"CARGO_BUILD_JOBS","value":"4"},
        {"name":"RUSTUP_HOME","value":"/usr/local/rustup"}
    ]);
    if !peers
        || spec["containers"].as_array().map(Vec::len) != Some(1)
        || ["initContainers", "ephemeralContainers"]
            .iter()
            .any(|field| {
                spec.get(field)
                    .is_some_and(|value| value.as_array().is_none_or(|list| !list.is_empty()))
            })
        || spec["volumes"] != expected_volumes
        || container["volumeMounts"] != expected_mounts
        || container["env"] != expected_env
        || ["envFrom", "volumeDevices", "lifecycle"]
            .iter()
            .any(|field| !container[field].is_null())
    {
        return Err(invalid("peer build Job differs from the isolated source, target or execution declared by the chart"));
    }
    Ok(())
}

pub(super) fn completed_build(
    client: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    input: &Input,
) -> Result<CompletedBuild, K8sError> {
    let read_job = |resource| {
        client.execute(K3sRequest::KubectlGet {
            resource,
            namespace: Some("cicd".into()),
            all_namespaces: false,
            selector: None,
            output: Some(KubectlOutput::Json),
        })
    };
    let mut response = read_job(input.role.job(&input.commit))?;
    if input.role == RuntimeRole::PgProxy
        && response.exit_code != 0
        && response.stderr.contains("(NotFound)")
    {
        response = read_job("job/forge-proxy-main-build".into())?;
    }
    if response.exit_code != 0 {
        return Err(K8sError::NotReady(
            "the local main build Job is unavailable".into(),
        ));
    }
    let job = read_json(&response.stdout)?;
    let spec = &job["spec"]["template"]["spec"];
    let complete = job["status"]["conditions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|condition| condition["type"] == "Complete" && condition["status"] == "True");
    let output = spec["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|volume| volume["name"] == "output")
        .and_then(|volume| volume["hostPath"]["path"].as_str())
        .map(|path| {
            Path::new(path)
                .join("target/release")
                .join(input.role.binary())
        });
    let container = &spec["containers"][0];
    let canonical_paths = container["workingDir"] == PEER_SOURCE;
    let mounts = container["volumeMounts"].as_array().into_iter().flatten();
    let has_output = mounts.clone().any(|mount| {
        mount["name"] == "output"
            && mount["mountPath"]
                == if canonical_paths {
                    PEER_SCRATCH
                } else {
                    "/out"
                }
            && mount["readOnly"] != true
    });
    let has_source = mounts.clone().any(|mount| {
        mount["name"] == "source"
            && mount["mountPath"]
                == if canonical_paths {
                    PEER_SOURCE
                } else {
                    "/source"
                }
            && mount["readOnly"] == true
    });
    let target_matches = container["env"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|env| {
            env["name"] == "CARGO_TARGET_DIR"
                && env["value"]
                    == if canonical_paths {
                        PEER_TARGET
                    } else {
                        "/out/target"
                    }
        });
    let source_dir_exists = spec["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|volume| volume["name"] == "source" && volume["hostPath"]["type"] == "Directory");
    let peer_manifest = match input.role {
        RuntimeRole::PgProxy | RuntimeRole::EventRelay => "/source/src/rust/runtime/Cargo.toml",
        RuntimeRole::Ci => "/source/src/rust/ci/Cargo.toml",
        RuntimeRole::WorkspaceControl | RuntimeRole::ProxyBootstrap => {
            "/source/src/rust/infrastructure/Cargo.toml"
        }
    };
    let peer_manifest = if canonical_paths {
        peer_manifest.trim_start_matches("/source/")
    } else {
        peer_manifest
    };
    let peers = container["args"].get(2).is_some_and(|v| v == peer_manifest);
    let mut args = vec![
        "build",
        "--manifest-path",
        if peers {
            peer_manifest
        } else {
            "/source/src/rust/Cargo.toml"
        },
        "--locked",
        "--offline",
        "--release",
        "-p",
        input.role.package(),
        "--bin",
        input.role.binary(),
    ];
    if input.role == RuntimeRole::EventRelay {
        args.extend(["--features", "jetstream"]);
    } else if input.role == RuntimeRole::WorkspaceControl {
        args.extend(["--no-default-features", "--features", "host"]);
    }
    let image = container["image"]
        .as_str()
        .filter(|image| {
            image
                .strip_prefix("localhost/forge-base@")
                .is_some_and(crate::base_image::sha256_digest)
        })
        .ok_or_else(|| invalid("runtime build Job has no digest-pinned Forge base image"))?;
    if canonical_paths {
        validate_canonical_builder(spec, input, peers)?;
    }
    if !complete
        || job["metadata"]["annotations"]["forge.thedevex.com/source-commit"] != input.commit
        || output.as_deref() != Some(input.artifact.as_path())
        || container["command"] != serde_json::json!(["/usr/local/cargo/bin/cargo"])
        || !has_output
        || !has_source
        || !source_dir_exists
        || !target_matches
        || container["args"] != serde_json::json!(args)
    {
        return Err(invalid(
            "artifact does not match the completed main runtime build Job",
        ));
    }
    let uid = job["metadata"]["uid"]
        .as_str()
        .ok_or_else(|| invalid("completed main build Job has no UID"))?;
    Ok(CompletedBuild {
        canonical_paths,
        peers,
        uid: uid.into(),
        image: image.into(),
    })
}

pub(super) fn revision(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn validate_artifact(input: &Input) -> Result<(), K8sError> {
    crate::validation::validate_no_parent_traversal("main runtime artifact", &input.artifact)?;
    if !input.artifact.is_absolute()
        || input.artifact.file_name().and_then(|s| s.to_str()) != Some(input.role.binary())
        || !revision(&input.commit)
        || !crate::base_image::sha256_digest(&format!("sha256:{}", input.sha256))
    {
        return Err(invalid(
            "expected a main commit and pinned runtime artifact",
        ));
    }
    Ok(())
}

pub(super) fn require_current_main(
    client: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    commit: &str,
) -> Result<(), K8sError> {
    let host = client.execute(K3sRequest::Hostname)?;
    let main = client.execute(K3sRequest::RuntimeMainCommit)?;
    if host.exit_code != 0
        || host.stdout_str().trim() != "mission-control"
        || main.exit_code != 0
        || main.stdout_str().trim() != commit
    {
        return Err(invalid(
            "main release must match origin/main on Mission Control",
        ));
    }
    Ok(())
}

pub(crate) fn stage(
    fs: &dyn FsOps,
    client: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    request: StageInput,
) -> Result<Report, K8sError> {
    let input = request.artifact;
    validate_artifact(&input)?;
    require_current_main(client, &input.commit)?;
    let build = completed_build(client, &input)?;
    let root = Path::new(ROOT);
    let destination = if input.role == RuntimeRole::Ci {
        let action = request
            .main_action
            .as_deref()
            .ok_or_else(|| invalid("CI staging requires a protected main action"))?;
        let main = ci_smoke::require_main_verification(fs, action, &input.commit)?;
        let identity = ci_smoke::require_planner_attestation(fs, client, &input, &build, &main)?;
        root.join(format!("forge-runtime-ci-{}-{identity}", input.commit))
    } else {
        if input.role == RuntimeRole::PgProxy && (build.peers || request.main_action.is_some()) {
            let action = request
                .main_action
                .as_deref()
                .ok_or_else(|| invalid("peer proxy staging requires a protected main action"))?;
            let main = ci_smoke::require_main_verification(fs, action, &input.commit)?;
            ci_smoke::require_peer_role(fs, &main, &input, build.peers)?;
        }
        require_smoke(fs, &input)?;
        if input.role == RuntimeRole::PgProxy {
            root.join(format!("forge-runtime-{}", input.commit))
        } else {
            root.join(format!(
                "forge-runtime-{}-{}",
                input.role.name(),
                input.commit
            ))
        }
    };
    let build_uid = build.uid;
    let binary_path = Path::new("bin").join(input.role.binary());
    let report = Report {
        source_ref: "refs/heads/main".into(),
        commit: input.commit,
        sha256: input.sha256,
        binary_path: destination.join(&binary_path),
        build_uid,
    };
    if fs.exists(destination.clone())? {
        return installed_release(fs, &destination, &report);
    }
    verify(fs, &input.artifact, &report.sha256)?;
    let FsResponse::Path(staged) = fs.execute(FsRequest::CreateProtectedStaging {
        parent: root.into(),
    })?
    else {
        return Err(K8sError::Io(
            "expected runtime release staging directory".into(),
        ));
    };
    let publish = || -> Result<(), K8sError> {
        let binary = staged.join(binary_path);
        let result = client.execute(K3sRequest::InstallRuntimeBinary {
            artifact: input.artifact,
            destination: binary.clone(),
        })?;
        if result.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: "stage main runtime binary".into(),
                exit_code: result.exit_code,
                stderr: result.stderr,
            });
        }
        let installed = protected_executable(fs, &binary)?;
        if !installed.starts_with(b"\x7fELF")
            || format!("{:x}", Sha256::digest(&installed)) != report.sha256
        {
            return Err(invalid(
                "installed runtime ELF differs from the admitted bytes",
            ));
        }
        fs.execute(FsRequest::PublishProtectedReport {
            path: staged.join("release.json"),
            bytes: serde_json::to_vec_pretty(&report)
                .map_err(|_| invalid("could not serialize runtime release"))?,
            max_bytes: 16 * 1024,
        })?;
        fs.execute(FsRequest::PublishDirectory {
            from: staged.clone(),
            to: destination.clone(),
        })?;
        Ok(())
    };
    if let Err(error) = publish() {
        fs.execute(FsRequest::RemoveDirAll(staged))?;
        // Another publisher can win or the rename can succeed before its reply
        // is lost. Only a matching protected installation settles either case.
        if !fs.exists(destination.clone())? {
            return Err(error);
        }
    }
    installed_release(fs, &destination, &report)
}

fn protected_executable(fs: &dyn FsOps, path: &Path) -> Result<Vec<u8>, K8sError> {
    match fs.execute(FsRequest::ReadRootOwnedExecutable {
        path: path.to_owned(),
        max_bytes: 128 * 1024 * 1024,
    }) {
        Ok(FsResponse::Bytes(bytes)) => Ok(bytes),
        _ => Err(invalid(
            "runtime executable requires protected ownership and mode 0755",
        )),
    }
}
fn protected_bytes(fs: &dyn FsOps, path: &Path, max_bytes: usize) -> Result<Vec<u8>, K8sError> {
    match fs.execute(FsRequest::ReadRootOwnedFile {
        path: path.to_owned(),
        max_bytes,
    }) {
        Ok(FsResponse::Bytes(bytes)) => Ok(bytes),
        _ => Err(invalid(
            "immutable runtime data is unavailable or has untrusted ownership",
        )),
    }
}

fn installed_release(
    fs: &dyn FsOps,
    directory: &Path,
    expected: &Report,
) -> Result<Report, K8sError> {
    let bytes = protected_executable(fs, &expected.binary_path)?;
    if !bytes.starts_with(b"\x7fELF") || format!("{:x}", Sha256::digest(&bytes)) != expected.sha256
    {
        return Err(invalid("immutable runtime ELF checksum mismatch"));
    }
    let raw = protected_bytes(fs, &directory.join("release.json"), 16 * 1024)?;
    let stored: Report = serde_json::from_slice(&raw)
        .map_err(|_| invalid("unreadable immutable runtime receipt"))?;
    if stored != *expected {
        return Err(invalid(
            "immutable runtime receipt differs from the admitted build",
        ));
    }
    fs.execute(FsRequest::ConfirmDirectoryPublication(directory.into()))?;
    Ok(stored)
}

#[cfg(test)]
#[path = "tests/job_lookup.rs"]
mod job_lookup_tests;
