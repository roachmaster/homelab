//! Exercise the same metadata, policy and ownership paths used by the repository commands.
use super::*;
use crate::boot::memory::{MemoryRepoFs, MemoryRepoProcess};
use serde_json::{json, Value};

fn metadata(set: &str, name: &str, dep: Vec<Value>) -> Value {
    let root = Path::new("/repo/src/rust").join(set);
    json!({"workspace_root":root,"target_directory":root.join("target"),"workspace_members":[name],"packages":[
        {"id":name,"name":name,"manifest_path":root.join(name).join("Cargo.toml"),"dependencies":dep},
        {"id":"foreign","name":"registry-copy","manifest_path":"/registry/foreign/Cargo.toml"}
    ]})
}

fn load(rows: &[(&str, Value)]) -> Result<Inventory, RepoToolError> {
    let root = Path::new("/repo/src/rust");
    let proc = MemoryRepoProcess::default();
    for (_, row) in rows {
        proc.push_response(0, &serde_json::to_vec(row).unwrap(), &[]);
    }
    Inventory::load(
        &proc,
        root,
        rows.iter()
            .map(|(s, _)| root.join(s).join("Cargo.toml"))
            .collect(),
    )
}

#[test]
fn unfiltered_manifest_discovery_rejects_unknown_missing_and_duplicate_peer_names() {
    let fs = MemoryRepoFs::new();
    let root = Path::new("/repo/src/rust");
    let index = include_str!("../../../../workspaces.yaml");
    for name in SETS {
        fs.seed(root.join(name).join("Cargo.toml"), "[workspace]");
    }
    fs.seed(root.join("workspaces.yaml"), index);
    assert_eq!(manifests(&fs, root).unwrap().len(), 10);
    let mixed = MemoryRepoFs::new();
    mixed.seed(root.join("workspaces.yaml"), index);
    mixed.seed(root.join("Cargo.toml"), "[workspace]");
    mixed.seed(root.join("kernel/Cargo.toml"), "[workspace]");
    assert!(manifests(&mixed, root)
        .unwrap_err()
        .to_string()
        .contains("coexists"));
    for replacement in ["invented", "kernel"] {
        fs.seed(
            root.join("workspaces.yaml"),
            index.replace("  - ci\n", &format!("  - {replacement}\n")),
        );
        assert!(manifests(&fs, root)
            .unwrap_err()
            .to_string()
            .contains("workspaces.yaml"));
    }
    fs.seed(root.join("workspaces.yaml"), index.replace("  - ci\n", ""));
    assert!(manifests(&fs, root)
        .unwrap_err()
        .to_string()
        .contains("missing workspace ci"));
    fs.seed(root.join("workspaces.yaml"), index);
    fs.seed(root.join("unowned/Cargo.toml"), "[workspace]");
    assert!(manifests(&fs, root)
        .unwrap_err()
        .to_string()
        .contains("unowned/Cargo.toml"));
}

#[test]
fn membership_uses_ids_and_rejects_duplicate_foreign_or_missing_owners() {
    let a = metadata("kernel", "shared", vec![]);
    let b = metadata("ci", "shared", vec![]);
    let inventory = load(&[("kernel", a.clone())]).unwrap();
    assert_eq!(inventory.members.len(), 1);
    assert!(inventory.owner("registry-copy").is_err());
    let error = load(&[("kernel", a.clone()), ("ci", b)])
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("ci/shared/Cargo.toml") && error.contains("duplicate owner"));
    let mut foreign = a.clone();
    foreign["packages"][0]["manifest_path"] = json!("/repo/src/rust/ci/shared/Cargo.toml");
    assert!(load(&[("kernel", foreign)])
        .err()
        .unwrap()
        .to_string()
        .contains("foreign"));
    let mut missing = a;
    missing["workspace_members"] = json!(["not-in-packages"]);
    assert!(load(&[("kernel", missing)])
        .err()
        .unwrap()
        .to_string()
        .contains("missing member"));
}

#[test]
fn production_edges_enforce_optional_only_pairs_while_dev_edges_remain_visible() {
    let to = metadata("runtime", "store", vec![]);
    let dep = json!({"name":"store","path":"/repo/src/rust/runtime/store","kind":"build","target":"cfg(unix)","optional":true,"features":["memory"],"uses_default_features":false});
    let applications = metadata("applications", "portal", vec![dep.clone()]);
    assert!(load(&[("applications", applications), ("runtime", to.clone())]).is_ok());
    let mut required = dep.clone();
    required["optional"] = false.into();
    let error = load(&[
        (
            "applications",
            metadata("applications", "portal", vec![required]),
        ),
        ("runtime", to.clone()),
    ])
    .err()
    .unwrap()
    .to_string();
    assert!(
        error.contains("applications/portal/Cargo.toml") && error.contains("exclusively optional")
    );
    let error = load(&[
        ("kernel", metadata("kernel", "core", vec![dep.clone()])),
        ("runtime", to.clone()),
    ])
    .err()
    .unwrap()
    .to_string();
    assert!(
        error.contains("kernel/core/Cargo.toml") && error.contains("forbidden production edge")
    );
    let mut test = dep;
    test["kind"] = "dev".into();
    let inventory = load(&[
        ("kernel", metadata("kernel", "core", vec![test.clone()])),
        ("runtime", to),
    ])
    .unwrap();
    assert_eq!(inventory.members["core"].package["dependencies"][0], test);
}

#[test]
fn feature_rows_preserve_qualified_dependency_aliases_and_cargo_weak_selectors() {
    let mut api = metadata("kernel", "api", vec![]);
    api["packages"][0]["features"] = json!({"server":[],"shared":[]});
    let mut relay = metadata(
        "ci",
        "relay",
        vec![
            json!({"name":"api","path":"/repo/src/rust/kernel/api","optional":true}),
            json!({"name":"third-party","rename":"alias","optional":true}),
        ],
    );
    relay["packages"][0]["features"] = json!({"shared":[],"enable":["dep:alias"]});
    let inventory = load(&[("kernel", api), ("ci", relay)]).unwrap();
    let rows = |input| {
        inventory
            .feature_rows(input)
            .unwrap()
            .into_iter()
            .map(|(_, f)| f)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rows("api/server,alias?/flag"),
        ["api/server", "alias?/flag,api/server"]
    );
    assert_eq!(rows("api?/server"), ["api?/server", "api?/server"]);
    assert_eq!(
        rows("shared enable"),
        ["api/shared", "relay/enable,relay/shared"]
    );
    assert!(inventory.feature_rows("alias").is_err());
    assert!(inventory.feature_rows("dep:alias").is_err());
    assert!(inventory.feature_rows("third-party/flag").is_err());
    assert!(inventory.feature_rows("unknown").is_err());
}

#[test]
fn bare_features_do_not_enable_an_unrelated_optional_dependency_in_the_same_peer() {
    let mut a = metadata("kernel", "a", vec![]);
    a["packages"][0]["features"] = json!({"common":[]});
    a["packages"].as_array_mut().unwrap().push(json!({"id":"b","name":"b","manifest_path":"/repo/src/rust/kernel/b/Cargo.toml","features":{},"dependencies":[{"name":"third","rename":"a","optional":true}]}));
    a["workspace_members"] = json!(["a", "b"]);
    let inventory = load(&[("kernel", a), ("ci", metadata("ci", "no-features", vec![]))]).unwrap();
    let rows = inventory.feature_rows("common common").unwrap();
    assert_eq!(rows[0].1, "common");
    assert!(rows[1].1.is_empty());

    let proc = MemoryRepoProcess::default();
    proc.push_response(101, b"", b"dependency does not have requested feature");
    let err = validate_rows(&proc, &rows).unwrap_err().to_string();
    assert!(err.contains("kernel/Cargo.toml") && err.contains("requested feature"));
}
