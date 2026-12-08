//! Capture every declared role after the protected main build UID is quiescent.
//! The compact result points to the sealed portal file manifest for companion
//! assets. Paths and package selections come from the installed verifier.
use crate::verifier::artifacts::{
    read_cargo_binary, seal_portal_artifacts, ArtifactExport, ArtifactSealRequest,
};
use crate::verifier::cargo_cache::CacheKey;
use crate::verifier::filesystem::{canonical, digest, publish_immutable, read_owned};
use forge_ci_common::release_inputs::{build_arguments, roles};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Instant,
};

const RELEASE_ASSETS_ARGV: [&str; 2] = ["/usr/bin/make", "release-assets"];

enum BuildStep {
    Role(String),
    Portal,
    Assets,
}

fn commands(toolchain: &Path, peers: bool) -> Vec<(BuildStep, Vec<String>)> {
    let cargo = toolchain.join("bin/cargo").to_string_lossy().into_owned();
    if peers {
        return forge_ci_common::release_inputs::peer_build_steps()
            .into_iter()
            .map(|step| {
                let name = step["step"].as_str().expect("installed step name");
                let kind = match name {
                    "portal" => BuildStep::Portal,
                    "release-assets" => BuildStep::Assets,
                    name => BuildStep::Role(name.into()),
                };
                let mut argv = vec![cargo.clone()];
                argv.extend(
                    step["argv"]
                        .as_array()
                        .expect("installed arguments")
                        .iter()
                        .map(|arg| arg.as_str().expect("installed argument").to_owned()),
                );
                (kind, argv)
            })
            .collect();
    }
    let mut commands: Vec<_> = build_arguments()
        .into_iter()
        .map(|(role, args)| {
            let mut argv = vec![cargo.clone()];
            argv.extend(args);
            (BuildStep::Role(role), argv)
        })
        .collect();
    let mut portal = vec![cargo];
    portal.extend(
        forge_ci_common::release_inputs::PORTAL_BUILD_ARGS
            .iter()
            .map(|arg| arg.to_string()),
    );
    commands.push((BuildStep::Portal, portal));
    commands.push((
        BuildStep::Assets,
        RELEASE_ASSETS_ARGV.into_iter().map(String::from).collect(),
    ));
    commands
}

pub(crate) struct BuildOutput {
    pub(crate) assets: PathBuf,
    pub(crate) portal_commands: Vec<Value>,
}

/// Only a successful UI operation can supply its bounded asset-location hint.
/// The private host still checks containment and contents after UID quiescence.
pub(crate) fn build(
    peers: bool,
    toolchain: &Path,
    log: &Path,
    stages: &mut Vec<Value>,
    mut run: impl FnMut(usize, Vec<String>) -> Result<i32, String>,
) -> Result<BuildOutput, String> {
    let owner = nix::unistd::geteuid().as_raw();
    let mut portal_commands = Vec::new();
    for (index, (step, argv)) in commands(toolchain, peers).into_iter().enumerate() {
        let stage = match &step {
            BuildStep::Role(role) => format!("release_build_{role}"),
            BuildStep::Portal => "portal_artifact_0".into(),
            BuildStep::Assets => "portal_artifact_1".into(),
        };
        let before = Instant::now();
        let offset = log.metadata().map_err(|_| "log_unavailable")?.len();
        let code = run(index, argv.clone())?;
        stages.push(json!({"name":stage,"status":if code==0{"passed"}else{"failed"},"returncode":code,"elapsed_ms":before.elapsed().as_millis()}));
        if code != 0 {
            return Err("artifact_build_failed".into());
        }
        if peers || !matches!(step, BuildStep::Role(_)) {
            portal_commands.push(json!({"argv":argv,"returncode":code}));
        }
        if matches!(step, BuildStep::Assets) {
            let bytes = read_owned(log, owner, 64 * 1024 * 1024)?;
            let mut paths = bytes
                .get(offset as usize..)
                .ok_or("artifact_log_span_invalid")?
                .split(|b| *b == b'\n')
                .filter_map(|line| line.strip_prefix(b"ASSETS "));
            let raw = paths
                .next()
                .filter(|path| !path.is_empty() && paths.next().is_none())
                .ok_or("artifact_assets_not_exact")?;
            let assets =
                PathBuf::from(std::str::from_utf8(raw).map_err(|_| "artifact_assets_non_utf8")?);
            return Ok(BuildOutput {
                assets,
                portal_commands,
            });
        }
    }
    Err("artifact_assets_not_exact".into())
}

/// The main host captures the existing portal export and the distribution
/// inventory under the same quiescent-build fence. Neither can authorize a
/// release-ready event without the matching protected smoke and promotion.
pub fn capture_release_artifacts(
    request: ArtifactSealRequest<'_>,
    source: &Path,
    profile: &CacheKey,
) -> Result<(ArtifactExport, Value), String> {
    capture_for_policy(
        request,
        source,
        profile,
        &forge_ci_common::native_policy::native_policy_sha256(),
    )
}

pub fn capture_for_policy(
    request: ArtifactSealRequest<'_>,
    source: &Path,
    profile: &CacheKey,
    policy: &str,
) -> Result<(ArtifactExport, Value), String> {
    let peers = policy == forge_ci_common::native_policy::peer_policy_sha256();
    if !peers && policy != forge_ci_common::native_policy::native_policy_sha256() {
        return Err("unrecognized installed release policy".into());
    }
    let actual_commands = request.commands;
    if peers && actual_commands != forge_ci_common::release_inputs::peer_command_witness() {
        return Err("peer Cargo command evidence does not match installed policy".into());
    }
    let results = request.results;
    let target = request.target;
    let build_uid = request.build_uid;
    let reader = request.reader_group;
    let cancelled = request.cancelled;
    if profile.branch_scope != "main"
        || digest(&canonical(&profile.compat_inputs)) != profile.compat_key
        || !profile.compat_inputs["toolchain"].is_object()
        || !profile.compat_inputs["compiler_and_feature_env"].is_object()
        || !profile.compat_inputs["repo_build_config"].is_object()
        || !profile.compat_inputs["host_platform"].is_string()
    {
        return Err("release_build_profile_invalid".into());
    }
    let export = seal_portal_artifacts(request)?;
    let mut inputs = capture(source, target, &export, results, build_uid, profile, peers)?;
    if peers {
        inputs["build_commands"] = json!(actual_commands);
    }
    let mut raw = canonical(&inputs);
    raw.push(b'\n');
    if cancelled.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    publish_immutable(
        results,
        &format!("{}.release-inputs.json", export.action_id),
        &raw,
        reader,
    )?;
    let mut receipt = json!({"schema_version":inputs["schema_version"],"manifest_sha256":digest(&raw),"role_count":roles().len(),"portal_manifest_sha256":export.manifest_sha256});
    if peers {
        receipt["workspace_map_sha256"] = inputs["workspace_map_sha256"].clone();
        receipt["policy_sha256"] = inputs["policy_sha256"].clone();
    }
    Ok((export, receipt))
}

fn capture(
    source: &Path,
    target: &Path,
    portal: &ArtifactExport,
    results: &Path,
    build_uid: u32,
    profile: &CacheKey,
    peers: bool,
) -> Result<Value, String> {
    let owner = nix::unistd::geteuid().as_raw();
    let protected = results.join(format!("{}.artifacts/manifest.json", portal.action_id));
    let raw = read_owned(&protected, owner, 4 * 1024 * 1024)?;
    if digest(&raw) != portal.manifest_sha256 {
        return Err("release_portal_export_changed".into());
    }
    let manifest = forge_ci_common::strict_json::strict_parse(&raw)
        .map_err(|_| "release_portal_manifest_invalid")?;
    let files = manifest["files"]
        .as_array()
        .ok_or("release_portal_manifest_invalid")?;
    let mut inventory = BTreeMap::new();
    for role in roles() {
        let bytes = read_cargo_binary(target, build_uid, &role.package, &role.binary, true)?;
        let sha = digest(&bytes);
        let name = format!("bin/{}", role.binary);
        let binary = json!({"path":name,"sha256":sha,"byte_count":bytes.len(),"executable":true});
        let rows = if role.name == "portal" {
            if !files.contains(&binary) || files.len() != portal.file_count {
                return Err("release_portal_binary_changed".into());
            }
            files.clone()
        } else {
            vec![binary]
        };
        inventory.insert(
            &role.name,
            json!({"binary":name,"sha256":sha,"byte_count":bytes.len(),
            "file_count":rows.len(),"files_sha256":digest(&canonical(&json!(rows)))}),
        );
    }
    let inputs = &profile.compat_inputs;
    let mut body = json!({"source_commit":portal.source_commit,"source_tree":portal.source_tree,
        "action_id":portal.action_id,"toolchain_sha256":digest(&canonical(&inputs["toolchain"])),"compiler_env":inputs["compiler_and_feature_env"],
        "host_platform":inputs["host_platform"],"build_config":inputs["repo_build_config"],
        "portal_manifest_sha256":portal.manifest_sha256,"roles":inventory});
    if peers {
        let files = forge_ci_common::release_inputs::workspace_file_map(|path| {
            read_owned(&source.join(path), owner, 16 * 1024 * 1024)
                .map_err(|err| format!("{path}: {err}"))
        })?;
        let map_digest = forge_ci_common::release_inputs::workspace_map_sha256(&files);
        if inputs["workspace_map_sha256"] != map_digest {
            return Err("release workspace inputs differ from the build profile".into());
        }
        body["schema_version"] = json!(2);
        body["policy_sha256"] = json!(forge_ci_common::native_policy::peer_policy_sha256());
        body["workspace_map_sha256"] = json!(map_digest);
        body["workspace_files"] = json!(files);
        body["build_steps"] = json!(forge_ci_common::release_inputs::peer_build_steps());
    } else {
        body["schema_version"] = json!(1);
        body["policy_sha256"] = json!(forge_ci_common::native_policy::native_policy_sha256());
        body["cargo_lock_sha256"] = json!(digest(&read_owned(
            &source.join("src/rust/Cargo.lock"),
            owner,
            16 * 1024 * 1024
        )?));
    }
    Ok(body)
}
