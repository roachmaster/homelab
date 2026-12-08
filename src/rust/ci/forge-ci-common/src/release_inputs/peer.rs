//! Installed Cargo workspace identities for protected builds. Only paths derived from
//! this policy can select an invoking manifest or lockfile.
use super::roles;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const PEER_WORKSPACES: &[&str] = &[
    "kernel",
    "ci",
    "ui",
    "ide",
    "runtime",
    "game",
    "authoring",
    "infrastructure",
    "interfaces",
    "applications",
];
pub const PEER_INDEX: &str = "src/rust/workspaces.yaml";
pub const INDEX_BYTES: &[u8] = include_bytes!("../../../../workspaces.yaml");

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFiles {
    pub manifest_sha256: String,
    pub lock_sha256: String,
}

pub fn workspace_file_map(
    mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<BTreeMap<String, WorkspaceFiles>, String> {
    if read(PEER_INDEX)? != INDEX_BYTES {
        return Err("shipping workspace index differs from the installed descriptor".into());
    }
    let mut files = BTreeMap::new();
    for &workspace in PEER_WORKSPACES {
        let mut hash = |name| {
            let path = format!("src/rust/{workspace}/{name}");
            let bytes = read(&path)?;
            if bytes.is_empty() {
                return Err(format!("empty release input: {path}"));
            }
            Ok::<String, String>(format!("{:x}", Sha256::digest(bytes)))
        };
        files.insert(
            workspace.to_owned(),
            WorkspaceFiles {
                manifest_sha256: hash("Cargo.toml")?,
                lock_sha256: hash("Cargo.lock")?,
            },
        );
    }
    Ok(files)
}

pub fn workspace_map_sha256(files: &BTreeMap<String, WorkspaceFiles>) -> String {
    let canonical = serde_json::to_vec(&json!(files)).expect("workspace digests serialize");
    format!("{:x}", Sha256::digest(canonical))
}

fn role_workspace(role: &str) -> Option<&'static str> {
    match role {
        "portal" => Some("applications"),
        "mcp" => Some("interfaces"),
        "source-agent" => Some("authoring"),
        "ci" => Some("ci"),
        "pg-proxy" => Some("runtime"),
        _ => None,
    }
}

fn peer_role_args(role: &str, mut argv: Vec<String>) -> Vec<String> {
    let workspace = role_workspace(role).expect("installed role workspace");
    let pos = argv
        .iter()
        .position(|v| v == "--manifest-path")
        .expect("installed Cargo argv");
    argv[pos + 1] = format!("src/rust/{workspace}/Cargo.toml");
    argv
}

fn peer_asset_args() -> Vec<String> {
    [
        "run",
        "--manifest-path",
        "src/rust/authoring/Cargo.toml",
        "--offline",
        "--locked",
        "-p",
        "forge-repo-tools",
        "--bin",
        "forge-repo",
        "--",
        "release-assets",
        "--prebuilt",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// Identifies the installed build command set that produced a peer-layout receipt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PeerBuild {
    CargoCutover,
    StudioWorker,
}

impl PeerBuild {
    pub fn for_policy(digest: &str) -> Option<Self> {
        use crate::native_policy::{cutover_policy_sha256, peer_policy_sha256};
        if digest == peer_policy_sha256() {
            Some(Self::StudioWorker)
        } else if digest == cutover_policy_sha256() {
            Some(Self::CargoCutover)
        } else {
            None
        }
    }
}

/// Compile all served WASM modules twice before the prebuilt asset step.
pub fn peer_build_steps() -> Vec<Value> {
    build_steps(PeerBuild::StudioWorker)
}

pub(crate) fn build_steps(build: PeerBuild) -> Vec<Value> {
    let mut steps = Vec::new();
    for (role, args) in super::build_arguments().into_iter().chain(std::iter::once((
        "portal".to_owned(),
        super::PORTAL_BUILD_ARGS
            .iter()
            .map(|arg| arg.to_string())
            .collect(),
    ))) {
        let spec = roles().iter().find(|r| r.name == role).unwrap();
        steps.push(
            json!({"step":role,"workspace":role_workspace(&role),"argv":peer_role_args(&role,args),
            "packages":[spec.package],"binary":spec.binary,"target":"host","features":spec.features,
            "default_features":true}),
        );
    }
    for pass in ["a", "b"] {
        let target_dir = format!("src/rust/target/release-wasm-{pass}");
        let mut packages = vec!["forge-portal-web", "forge-game-scout"];
        if build == PeerBuild::StudioWorker {
            packages.push("forge-studio");
        }
        let mut argv = vec![
            "build",
            "--manifest-path",
            "src/rust/applications/Cargo.toml",
            "--offline",
            "--locked",
            "--release",
            "--no-default-features",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
            &target_dir,
        ];
        for package in &packages {
            argv.extend(["-p", *package]);
        }
        argv.extend(["--features", "forge-game-scout/playtest-wasm", "--lib"]);
        if build == PeerBuild::StudioWorker {
            argv.extend(["--example", "studio_worker"]);
        }
        let mut step = json!({"step":format!("wasm-{pass}"),"workspace":"applications",
            "packages":packages,"target":"wasm32-unknown-unknown","kind":"lib",
            "features":["forge-game-scout/playtest-wasm"],"default_features":false,
            "argv":argv});
        if build == PeerBuild::StudioWorker {
            step["examples"] = json!([{"package":"forge-studio","name":"studio_worker"}]);
        }
        steps.push(step);
    }
    for (package, feature, binary) in [
        ("forge-portal-web", "build-assets", "forge-ui-assets"),
        ("forge-game-scout", "cook", "forge-scout-cook"),
    ] {
        steps.push(json!({"step":binary,"workspace":"applications","packages":[package],
            "binary":binary,"target":"host","features":[feature],"default_features":true,
            "argv":["build","--manifest-path","src/rust/applications/Cargo.toml","--offline","--locked",
            "-p",package,"--features",feature,"--bin",binary]}));
    }
    steps.push(json!({"step":"release-assets","workspace":"authoring","argv":peer_asset_args(),"packages":["forge-repo-tools"],
        "binary":"forge-repo","target":"host","features":[],"default_features":true}));
    steps
}

/// Exact accepted evidence. Capture supplies actual runner argv after each successful
/// exit. Verifiers reconstruct the installed commands for comparison with that evidence.
pub fn peer_command_witness() -> Vec<Value> {
    command_witness(PeerBuild::StudioWorker)
}

pub fn command_witness(build: PeerBuild) -> Vec<Value> {
    build_steps(build)
        .iter()
        .map(|step| {
            let mut argv = vec![json!("/opt/forge-ci/toolchain/bin/cargo")];
            argv.extend(
                step["argv"]
                    .as_array()
                    .expect("installed Cargo arguments")
                    .iter()
                    .cloned(),
            );
            json!({"argv":argv,"returncode":0})
        })
        .collect()
}

pub(super) fn check_peer_inputs(build: PeerBuild, input: &Value, reference: &Value) -> bool {
    let Ok(files) = serde_json::from_value::<BTreeMap<String, WorkspaceFiles>>(
        input["workspace_files"].clone(),
    ) else {
        return false;
    };
    files.len() == PEER_WORKSPACES.len()
        && PEER_WORKSPACES.iter().all(|workspace| {
            files.get(*workspace).is_some_and(|file| {
                super::sha256(&file.lock_sha256) && super::sha256(&file.manifest_sha256)
            })
        })
        && reference["workspace_map_sha256"] == workspace_map_sha256(&files)
        && input["workspace_map_sha256"] == reference["workspace_map_sha256"]
        && input["build_steps"] == json!(build_steps(build))
        && input["build_commands"] == json!(command_witness(build))
        && input.get("cargo_lock_sha256").is_none()
}
