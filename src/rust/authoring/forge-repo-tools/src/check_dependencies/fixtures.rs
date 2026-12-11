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
        let dependency = bad.get_mut("forge-template").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|dependency| dependency["name"] == "forge-core")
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
        bad.get_mut("forge-ci-common").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "ureq",
                "kind": null,
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "optional": true
            }));
        fixtures.push(("HTTP transport in zero-I/O CI contract crate", bad));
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
                "path": rust_root.join("authoring/forge-agent").to_string_lossy(),
                "optional": true
            }));
        fixtures.push(("capability-to-host cycle", bad));
    }
    if let Some(portal) = packages.get("forge-portal-web") {
        for name in ["forge-core", "sha2"] {
            let mut bad = packages.clone();
            let mut web = portal.clone();
            let dependencies = web["dependencies"].as_array_mut().unwrap();
            let dependency = dependencies
                .iter_mut()
                .find(|dep| dep["name"] == name && dep["kind"].is_null())
                .ok_or_else(|| {
                    RepoToolError::Violation(format!(
                        "Missing expected Portal capability dependency: {name}"
                    ))
                })?;
            dependency["optional"] = json!(false);
            bad.insert("forge-portal-web".into(), web);
            fixtures.push(("host capability enabled in portable Portal default", bad));
        }
    }
    for (source, target, label) in [
        ("forge-ui", "forge-ide", "UI to IDE edge"),
        (
            "forge-web-host",
            "forge-postgres",
            "generic host to database edge",
        ),
        (
            "forge-asset-pipeline",
            "forge-game-scout",
            "asset cooker to game title edge",
        ),
        (
            "forge-portal-web",
            "forge-game-engine",
            "Portal to game engine edge",
        ),
        ("forge-ui", "forge-game-engine", "UI to game engine edge"),
        ("forge-game-engine", "forge-ui", "game engine to UI edge"),
    ] {
        let mut bad = packages.clone();
        let target_path = packages[target]["manifest_path"]
            .as_str()
            .and_then(|p| Path::new(p).parent())
            .ok_or_else(|| RepoToolError::Parse(format!("Missing manifest path for {target}")))?;
        bad.get_mut(source).unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": target,
                "kind": null,
                "path": target_path,
                "optional": false,
            }));
        fixtures.push((label, bad));
    }
    for (source, target) in [
        ("forge-web-host", "rustls"),
        ("forge-game-engine", "serde"),
        ("forge-portal-web", "sha2"),
    ] {
        let mut bad = packages.clone();
        bad.get_mut(source).unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": target,
                "kind": null,
                "target": "cfg(target_arch = \"wasm32\")",
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "optional": false,
            }));
        fixtures.push(("unapproved target dependency", bad));
    }
    for (kind, features, label) in [
        ("build", json!([]), "missing Studio build-time generator"),
        (
            "normal",
            json!(["server"]),
            "private Studio server activated by Portal",
        ),
    ] {
        let mut bad = packages.clone();
        let deps = bad.get_mut("forge-portal-web").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap();
        let dep = deps
            .iter_mut()
            .find(|d| d["name"] == "forge-studio" && d["kind"].as_str().unwrap_or("normal") == kind)
            .unwrap();
        dep["features"] = features;
        fixtures.push((label, bad));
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
