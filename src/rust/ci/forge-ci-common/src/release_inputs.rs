//! The installed verifier builds the same roles that have declared release
//! consumers. Candidate input cannot select a package, executable or namespace.
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
pub(crate) mod peer;
pub use peer::{
    command_witness, peer_build_steps, peer_command_witness, workspace_file_map,
    workspace_map_sha256, PeerBuild, WorkspaceFiles, INDEX_BYTES, PEER_INDEX, PEER_WORKSPACES,
};

fn sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReleaseRole {
    pub name: String,
    pub namespace: String,
    pub package: String,
    pub binary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
}

pub fn roles() -> &'static [ReleaseRole] {
    static ROLES: LazyLock<Vec<ReleaseRole>> = LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../../../../resources/deploy/k8s/charts/forge-jetstream/files/release-roles.json"
        ))
        .expect("compiled release role declaration")
    });
    &ROLES
}

/// The portal already has a separate release build and asset export. Build
/// the other declared consumers without changing that existing command.
pub const PORTAL_BUILD_ARGS: &[&str] = &[
    "build",
    "--manifest-path",
    "src/rust/Cargo.toml",
    "--offline",
    "--locked",
    "--release",
    "-p",
    "forge-portal-web",
    "--bin",
    "forge-ide-web-host",
    "--features",
    "host,playtest-mount,studio-mount",
    "--jobs",
    "2",
];

pub fn build_arguments() -> Vec<(String, Vec<String>)> {
    roles()
        .iter()
        .filter(|role| role.name != "portal")
        .map(|role| {
            let mut args: Vec<String> = [
                "build",
                "--manifest-path",
                "src/rust/Cargo.toml",
                "--locked",
                "--offline",
                "--release",
                "-p",
                &role.package,
                "--bin",
                &role.binary,
                "--jobs",
                "2",
            ]
            .into_iter()
            .map(String::from)
            .collect();
            if !role.features.is_empty() {
                args.extend(["--features".into(), role.features.join(",")]);
            }
            (role.name.clone(), args)
        })
        .collect()
}

/// Verify the complete inventory captured by the protected main host and bind
/// one rebuild to its declared role. The caller must supply an authenticated
/// main result; an application's announcement cannot substitute for it.
pub fn verify_role(
    main: &serde_json::Value,
    raw: &[u8],
    role: &str,
    binary_sha256: &str,
) -> Result<(), &'static str> {
    use sha2::{Digest, Sha256};
    let reference = &main["release_build_inputs"];
    let version = reference["schema_version"].as_u64();
    if !matches!(version, Some(1 | 2))
        || reference["role_count"].as_u64() != Some(roles().len() as u64)
        || reference["manifest_sha256"] != format!("{:x}", Sha256::digest(raw))
        || !sha256(binary_sha256)
    {
        return Err("release inventory is absent or its digest differs from main");
    }
    let input =
        crate::strict_json::strict_parse(raw).map_err(|_| "invalid protected release inventory")?;
    let declared = roles();
    let policy = if version == Some(2) {
        let digest = main["policy_sha256"].as_str().unwrap_or_default();
        let build = PeerBuild::for_policy(digest).ok_or("unrecognized peer workspace policy")?;
        if !peer::check_peer_inputs(build, &input, reference)
            || reference["policy_sha256"] != digest
        {
            return Err("peer workspace inventory differs from its protected build");
        }
        digest.to_owned()
    } else {
        if main
            .get("policy_sha256")
            .is_some_and(|policy| policy != &crate::native_policy::native_policy_sha256())
            || reference.get("workspace_map_sha256").is_some()
            || reference.get("policy_sha256").is_some()
            || input.get("workspace_files").is_some()
            || input.get("build_steps").is_some()
            || input.get("build_commands").is_some()
            || input.get("workspace_map_sha256").is_some()
            || !input["cargo_lock_sha256"].as_str().is_some_and(sha256)
        {
            return Err("invalid single-workspace release inventory");
        }
        crate::native_policy::native_policy_sha256()
    };
    if input["schema_version"] != reference["schema_version"]
        || input["action_id"] != main["action_id"]
        || input["source_tree"] != main["candidate_tree"]
        || input["source_commit"] != main["candidate_commit"]
        || input["policy_sha256"] != policy
        || input["portal_manifest_sha256"] != reference["portal_manifest_sha256"]
        || input["portal_manifest_sha256"] != main["artifact_export"]["manifest_sha256"]
        || !["toolchain_sha256", "portal_manifest_sha256"]
            .iter()
            .all(|key| input[key].as_str().is_some_and(sha256))
        || !input["compiler_env"].is_object()
        || !input["build_config"].is_object()
        || input["host_platform"].as_str().is_none_or(str::is_empty)
        || input["roles"].as_object().map(|map| map.len()) != Some(declared.len())
    {
        return Err(
            "release inventory does not match its verified source, build policy or role set",
        );
    }
    for declared in declared {
        let item = &input["roles"][&declared.name];
        let count = item["file_count"].as_u64();
        if item["binary"] != format!("bin/{}", declared.binary)
            || !item["byte_count"]
                .as_u64()
                .is_some_and(|n| (1..=64 * 1024 * 1024).contains(&n))
            || !(if declared.name == "portal" {
                count.is_some_and(|n| (7..=1024).contains(&n))
            } else {
                count == Some(1)
            })
            || !["sha256", "files_sha256"]
                .iter()
                .all(|key| item[key].as_str().is_some_and(sha256))
        {
            return Err("protected release inventory has an incomplete role");
        }
    }
    if input["roles"][role]["sha256"] != binary_sha256 {
        return Err("rebuilt role executable differs from protected main");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
