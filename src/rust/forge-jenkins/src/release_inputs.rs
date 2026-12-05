//! The installed verifier builds the same roles that have declared release
//! consumers. Candidate input cannot select a package, executable or namespace.
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReleaseRole {
    pub name: String,
    pub namespace: String,
    pub package: String,
    pub binary: String,
}

pub fn roles() -> &'static [ReleaseRole] {
    static ROLES: LazyLock<Vec<ReleaseRole>> = LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../../../../deploy/k8s/charts/forge-jetstream/files/release-roles.json"
        ))
        .expect("compiled release role declaration")
    });
    &ROLES
}

/// The portal already has a separate release build and asset export. Build
/// the other declared consumers without changing that existing command.
pub fn build_arguments() -> Vec<String> {
    let mut args: Vec<String> = [
        "build",
        "--manifest-path",
        "src/rust/Cargo.toml",
        "--offline",
        "--locked",
        "--release",
        "--jobs",
        "2",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for role in roles().iter().filter(|role| role.name != "portal") {
        args.extend([
            "--package".into(),
            role.package.clone(),
            "--bin".into(),
            role.binary.clone(),
        ]);
    }
    args
}
