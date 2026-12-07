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
                "path": rust_root.join("forge-clients").to_string_lossy(),
                "optional": false
            }));
        fixtures.push(("core-to-implementation edge", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-terminal").unwrap()["dependencies"][0]["path"] =
            json!(rust_root.join("wrong-package").to_string_lossy());
        fixtures.push(("wrong dependency origin", bad));
    }
    {
        let mut bad = packages.clone();
        bad.insert("unreviewed-package".into(), json!({}));
        fixtures.push(("unreviewed membership", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-terminal").unwrap()["features"]["jobs"] = json!(["forge-clients/disk"]);
        fixtures.push(("incorrect jobs forwarding", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-template").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-clients",
                "kind": null,
                "path": rust_root.join("forge-clients").to_string_lossy(),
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
