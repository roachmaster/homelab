use super::validate::validate_packages;
use crate::error::RepoToolError;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub(super) fn verify_negative_fixtures(
    packages: &BTreeMap<String, Value>,
    rust_root: &Path,
) -> Result<usize, RepoToolError> {
    let mut fixtures: Vec<(&str, BTreeMap<String, Value>)> = Vec::new();

    {
        let mut bad = packages.clone();
        bad.get_mut("forge-core").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-clients",
                "kind": null,
                "path": rust_root.join("kernel/forge-clients").to_string_lossy(),
                "optional": false
            }));
        fixtures.push(("core-to-implementation edge", bad));
    }
    {
        let mut bad = packages.clone();
        let dependency = bad.get_mut("forge-local").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|dependency| dependency["name"] == "forge-ci-common")
            .unwrap();
        dependency["path"] = json!(rust_root.join("wrong-package").to_string_lossy());
        fixtures.push(("wrong dependency origin", bad));
    }
    {
        let mut bad = packages.clone();
        bad.insert("unreviewed-package".into(), json!({}));
        fixtures.push(("unreviewed membership", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-local").unwrap()["features"]["terminal-jenkins"] = json!([]);
        fixtures.push(("terminal missing application Jenkins feature", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-template").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-clients",
                "kind": null,
                "path": rust_root.join("kernel/forge-clients").to_string_lossy(),
                "optional": false
            }));
        fixtures.push(("renderer runtime dependency", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-template").unwrap()["features"]["default"] = json!(["cli"]);
        fixtures.push(("template CLI enabled by default", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-template").unwrap()["features"]["cli"] = json!(["dep:serde_json"]);
        fixtures.push(("CLI feature enabling a dependency", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-ide").unwrap()["features"]["default"] = json!(["cli"]);
        fixtures.push(("IDE CLI enabled by default", bad));
    }
    {
        let mut bad = packages.clone();
        for dep in bad.get_mut("forge-ide").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
        {
            if dep["name"] == "serde_yaml_ng" {
                dep["optional"] = json!(false);
            }
        }
        fixtures.push(("mandatory YAML dependency", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-core").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "syn",
                "kind": null,
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "optional": false
            }));
        fixtures.push(("parser in core", bad));
    }
    for (source, target) in [
        ("forge-remote", "serde_json"),
        ("forge-core", "rustls"),
        ("forge-local", "hyper"),
    ] {
        let mut bad = packages.clone();
        bad.get_mut(source).unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": target,
                "kind": null,
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "optional": false
            }));
        fixtures.push(("network/codec leakage", bad));
    }
    for (pkg, dep_name) in [
        ("forge-ide", "forge-remote"),
        ("forge-remote-https", "forge-ide"),
    ] {
        let mut bad = packages.clone();
        for dep in bad.get_mut(pkg).unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
        {
            if dep["name"] == dep_name {
                dep["optional"] = json!(false);
            }
        }
        fixtures.push(("mandatory optional capability edge", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-ide").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-agent",
                "kind": null,
                "path": rust_root.join("forge-agent").to_string_lossy(),
                "optional": true
            }));
        fixtures.push(("capability-to-host cycle", bad));
    }
    for (source, target) in [
        ("forge-ide-ui", "forge-ide"),
        ("forge-ide-web", "forge-ide-web-host"),
    ] {
        let mut bad = packages.clone();
        bad.get_mut(source).unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": target,
                "kind": null,
                "path": rust_root.join(target).to_string_lossy(),
                "optional": false
            }));
        fixtures.push(("native dependency in portable UI", bad));
    }
    {
        let mut bad = packages.clone();
        for dep in bad.get_mut("forge-ide-web").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
        {
            if dep["name"] == "forge-template" {
                dep["optional"] = json!(false);
            }
        }
        fixtures.push(("generator in WASM facade", bad));
    }
    {
        let mut bad = packages.clone();
        for dep in bad.get_mut("forge-ide-web").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
        {
            if dep["name"] == "forge-game-runtime" {
                dep["target"] = Value::Null;
            }
        }
        fixtures.push(("game runtime in native UI tooling", bad));
    }
    {
        let mut bad = packages.clone();
        for dep in bad.get_mut("forge-ide-web").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
        {
            if dep["name"] == "sha2" && dep["optional"] == json!(false) {
                dep["target"] = Value::Null;
            }
        }
        fixtures.push(("cooked asset digest in default native UI tooling", bad));
    }
    {
        let mut bad = packages.clone();
        if !bad.contains_key("forge-ui") {
            bad.insert(
                "forge-ui".into(),
                json!({
                    "name": "forge-ui",
                    "manifest_path": rust_root.join("ui/forge-ui/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-ui", "kind": ["lib"] }]
                }),
            );
        }
        bad.get_mut("forge-ui").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-ide",
                "kind": null,
                "path": rust_root.join("forge-ide").to_string_lossy(),
                "optional": false
            }));
        fixtures.push(("forge-ui to forge-ide edge", bad));
    }
    {
        let mut bad = packages.clone();
        if !bad.contains_key("forge-web-host") {
            bad.insert(
                "forge-web-host".into(),
                json!({
                    "name": "forge-web-host",
                    "manifest_path": rust_root.join("runtime/forge-web-host/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-web-host", "kind": ["lib"] }]
                }),
            );
        }
        bad.get_mut("forge-web-host").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-postgres",
                "kind": null,
                "path": rust_root.join("runtime/forge-postgres").to_string_lossy(),
                "optional": false
            }));
        fixtures.push(("forge-web-host to forge-postgres edge", bad));
    }
    {
        let mut bad = packages.clone();
        if !bad.contains_key("forge-web-host") {
            bad.insert(
                "forge-web-host".into(),
                json!({
                    "name": "forge-web-host",
                    "manifest_path": rust_root.join("runtime/forge-web-host/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-web-host", "kind": ["lib"] }]
                }),
            );
        }
        bad.get_mut("forge-web-host").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "rustls",
                "kind": null,
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "optional": false
            }));
        fixtures.push(("forge-web-host to rustls edge", bad));
    }
    {
        let mut bad = packages.clone();
        if !bad.contains_key("forge-game-engine") {
            bad.insert(
                "forge-game-engine".into(),
                json!({
                    "name": "forge-game-engine",
                    "manifest_path": rust_root.join("game/forge-game-engine/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-game-engine", "kind": ["lib"] }]
                }),
            );
        }
        bad.get_mut("forge-game-engine").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "serde",
                "kind": null,
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "optional": false
            }));
        fixtures.push(("forge-game-engine to serde edge", bad));
    }
    {
        let mut bad = packages.clone();
        if !bad.contains_key("forge-asset-pipeline") {
            bad.insert(
                "forge-asset-pipeline".into(),
                json!({
                    "name": "forge-asset-pipeline",
                    "manifest_path": rust_root.join("authoring/forge-asset-pipeline/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-asset-pipeline", "kind": ["lib"] }]
                }),
            );
        }
        if !bad.contains_key("forge-game-scout") {
            bad.insert(
                "forge-game-scout".into(),
                json!({
                    "name": "forge-game-scout",
                    "manifest_path": rust_root.join("games/forge-game-scout/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-game-scout", "kind": ["lib"] }]
                }),
            );
        }
        bad.get_mut("forge-asset-pipeline").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-game-scout",
                "kind": null,
                "path": rust_root.join("games/forge-game-scout").to_string_lossy(),
                "optional": false
            }));
        fixtures.push(("forge-asset-pipeline to forge-game-scout edge", bad));
    }
    {
        let mut bad = packages.clone();
        if !bad.contains_key("forge-portal-web") {
            bad.insert(
                "forge-portal-web".into(),
                json!({
                    "name": "forge-portal-web",
                    "manifest_path": rust_root.join("portal/forge-portal-web/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-portal-web", "kind": ["lib"] }]
                }),
            );
        }
        if !bad.contains_key("forge-game-engine") {
            bad.insert(
                "forge-game-engine".into(),
                json!({
                    "name": "forge-game-engine",
                    "manifest_path": rust_root.join("game/forge-game-engine/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-game-engine", "kind": ["lib"] }]
                }),
            );
        }
        bad.get_mut("forge-portal-web").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-game-engine",
                "kind": null,
                "target": "cfg(target_arch = \"wasm32\")",
                "path": rust_root.join("game/forge-game-engine").to_string_lossy(),
                "optional": false
            }));
        fixtures.push(("forge-portal-web (wasm32) to forge-game-engine edge", bad));
    }
    {
        let mut bad = packages.clone();
        if !bad.contains_key("forge-portal-web") {
            bad.insert(
                "forge-portal-web".into(),
                json!({
                    "name": "forge-portal-web",
                    "manifest_path": rust_root.join("portal/forge-portal-web/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-portal-web", "kind": ["lib"] }]
                }),
            );
        }
        bad.get_mut("forge-portal-web").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "sha2",
                "kind": null,
                "target": "cfg(target_arch = \"wasm32\")",
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "optional": false
            }));
        fixtures.push(("forge-portal-web (wasm32) to sha2 edge", bad));
    }
    {
        let mut bad = packages.clone();
        if !bad.contains_key("forge-ui") {
            bad.insert(
                "forge-ui".into(),
                json!({
                    "name": "forge-ui",
                    "manifest_path": rust_root.join("ui/forge-ui/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-ui", "kind": ["lib"] }]
                }),
            );
        }
        if !bad.contains_key("forge-game-engine") {
            bad.insert(
                "forge-game-engine".into(),
                json!({
                    "name": "forge-game-engine",
                    "manifest_path": rust_root.join("game/forge-game-engine/Cargo.toml").to_string_lossy(),
                    "dependencies": [],
                    "features": { "default": [] },
                    "targets": [{ "name": "forge-game-engine", "kind": ["lib"] }]
                }),
            );
        }
        bad.get_mut("forge-ui").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-game-engine",
                "kind": null,
                "path": rust_root.join("game/forge-game-engine").to_string_lossy(),
                "optional": false
            }));
        bad.get_mut("forge-game-engine").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-ui",
                "kind": null,
                "path": rust_root.join("ui/forge-ui").to_string_lossy(),
                "optional": false
            }));
        fixtures.push((
            "bidirectional ui/game edge (forge-ui <-> forge-game-engine)",
            bad,
        ));
    }

    let count = fixtures.len();
    for (label, fixture) in fixtures {
        if validate_packages(&fixture, rust_root).is_ok() {
            return Err(RepoToolError::Violation(format!(
                "Negative fixture unexpectedly accepted: {label}"
            )));
        }
    }
    Ok(count)
}
