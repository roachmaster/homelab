use super::policy::{external_allowed, ALLOWED_EDGES, WORKSPACE_MEMBERS};
use crate::error::RepoToolError;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

pub(super) fn canonical_or_normalized(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| normalize_path(path))
}

pub(super) fn feature_list<'a>(pkg: &'a Value, feature: &str) -> Vec<&'a str> {
    pkg.get("features")
        .and_then(|f| f.get(feature))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

pub(super) fn deps_of(pkg: &Value) -> &[Value] {
    pkg.get("dependencies")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub(super) fn find_dep<'a>(pkg: &'a Value, name: &str) -> Option<&'a Value> {
    deps_of(pkg)
        .iter()
        .find(|d| d.get("name").and_then(Value::as_str) == Some(name))
}

fn expected_local_package_path(
    packages: &BTreeMap<String, Value>,
    rust_root: &Path,
    target: &str,
) -> Result<PathBuf, RepoToolError> {
    if let Some(manifest_path) = packages
        .get(target)
        .and_then(|pkg| pkg.get("manifest_path"))
        .and_then(Value::as_str)
    {
        let parent = Path::new(manifest_path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| {
                RepoToolError::Violation(format!(
                    "Invalid manifest_path for local package {target}: {manifest_path}"
                ))
            })?;
        return Ok(canonical_or_normalized(parent));
    }
    Ok(canonical_or_normalized(&rust_root.join(target)))
}

/// Validate workspace package metadata against the local DAG, external crate allowlist,
/// and feature-isolation invariants.
pub fn validate_packages(
    packages: &BTreeMap<String, Value>,
    rust_root: &Path,
) -> Result<(), RepoToolError> {
    let expected_members: BTreeSet<&str> = WORKSPACE_MEMBERS.iter().copied().collect();
    let actual_members: BTreeSet<&str> = packages.keys().map(String::as_str).collect();
    if actual_members != expected_members {
        return Err(RepoToolError::Violation(
            "Workspace membership changed; review the architecture guard explicitly.".into(),
        ));
    }

    let mut allowed_map: BTreeMap<&str, BTreeSet<(&str, &str)>> = BTreeMap::new();
    for &m in WORKSPACE_MEMBERS {
        allowed_map.insert(m, BTreeSet::new());
    }
    for &(src, dst, kind) in ALLOWED_EDGES {
        allowed_map.entry(src).or_default().insert((dst, kind));
    }

    let mut edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (name, pkg) in packages {
        edges.insert(name.as_str(), BTreeSet::new());
        for dep in deps_of(pkg) {
            let target = dep.get("name").and_then(Value::as_str).unwrap_or("");
            let kind = dep.get("kind").and_then(Value::as_str).unwrap_or("normal");
            if external_allowed(name, kind).contains(&target) {
                let has_path = dep.get("path").and_then(Value::as_str).is_some();
                let source = dep.get("source").and_then(Value::as_str).unwrap_or("");
                if has_path || !source.starts_with("registry+") {
                    return Err(RepoToolError::Violation(format!(
                        "Unexpected external dependency origin: {target}"
                    )));
                }
                continue;
            }
            if !allowed_map
                .get(name.as_str())
                .is_some_and(|set| set.contains(&(target, kind)))
            {
                return Err(RepoToolError::Violation(format!(
                    "Forbidden dependency: {name} -> {target} ({kind})"
                )));
            }
            let expected_path = expected_local_package_path(packages, rust_root, target)?;
            let dep_path = dep.get("path").and_then(Value::as_str);
            if dep_path.is_none_or(|p| canonical_or_normalized(Path::new(p)) != expected_path) {
                return Err(RepoToolError::Violation(format!(
                    "Dependency is not the intended local package: {name} -> {target}"
                )));
            }
            if let Some(target_key) = packages.keys().find(|k| k.as_str() == target) {
                edges
                    .entry(name.as_str())
                    .or_default()
                    .insert(target_key.as_str());
            }
        }
    }

    // Feature isolation invariants
    let jenkins = &packages["forge-ci-common"];
    if !feature_list(jenkins, "default").is_empty() {
        return Err(RepoToolError::Violation(
            "Jenkins native HTTP must remain opt-in".into(),
        ));
    }
    if !find_dep(jenkins, "ureq")
        .and_then(|d| d.get("optional"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(RepoToolError::Violation(
            "Jenkins HTTP transport must remain optional".into(),
        ));
    }
    if !find_dep(jenkins, "forge-clients")
        .and_then(|d| d.get("optional"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(RepoToolError::Violation(
            "Jenkins process client must remain optional under provisioning".into(),
        ));
    }
    for name in ["forge-local", "forge-terminal"] {
        let selected = &packages[name];
        if feature_list(selected, "default").contains(&"jenkins") {
            return Err(RepoToolError::Violation(
                "Jenkins must not expand existing CLI defaults".into(),
            ));
        }
        if !find_dep(selected, "forge-ci-common")
            .and_then(|d| d.get("optional"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err(RepoToolError::Violation(
                "Jenkins capability dependency must remain optional".into(),
            ));
        }
    }

    let clients = &packages["forge-clients"];
    if !feature_list(clients, "default").is_empty() {
        return Err(RepoToolError::Violation(
            "forge-clients default feature set must remain empty".into(),
        ));
    }
    if !find_dep(clients, "nix")
        .and_then(|d| d.get("optional"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(RepoToolError::Violation(
            "forge-clients nix dependency must remain optional".into(),
        ));
    }

    let web = &packages["forge-ide-web"];
    if !feature_list(web, "default").is_empty() {
        return Err(RepoToolError::Violation(
            "WASM facade must not enable native generation by default".into(),
        ));
    }
    for dep in deps_of(web) {
        let name = dep.get("name").and_then(Value::as_str).unwrap_or("");
        let target = dep.get("target").and_then(Value::as_str);
        let optional = dep
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if name == "sha2" && target == Some(r#"cfg(target_arch = "wasm32")"#) {
            continue;
        }
        if matches!(
            name,
            "forge-core" | "forge-template" | "serde_yaml_ng" | "sha2"
        ) && !optional
        {
            return Err(RepoToolError::Violation(
                "Asset build dependency leaked into WASM default".into(),
            ));
        }
        if name == "forge-game-runtime" && target != Some(r#"cfg(target_arch = "wasm32")"#) {
            return Err(RepoToolError::Violation(
                "Game runtime must remain a WASM-only dependency of forge-ide-web".into(),
            ));
        }
    }

    let ide = &packages["forge-ide"];
    if !feature_list(ide, "default").is_empty() {
        return Err(RepoToolError::Violation(
            "IDE YAML/CLI/remote must remain opt-in".into(),
        ));
    }
    for dep in deps_of(ide) {
        let name = dep.get("name").and_then(Value::as_str).unwrap_or("");
        let optional = dep
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if matches!(
            name,
            "serde" | "serde_yaml_ng" | "forge-remote" | "nix" | "serde_json"
        ) && !optional
        {
            return Err(RepoToolError::Violation(
                "IDE integration dependencies must remain optional".into(),
            ));
        }
    }

    let https = &packages["forge-remote-https"];
    if !feature_list(https, "default").is_empty() {
        return Err(RepoToolError::Violation(
            "HTTPS IDE codec must remain opt-in".into(),
        ));
    }
    if !find_dep(https, "forge-ide")
        .and_then(|d| d.get("optional"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(RepoToolError::Violation(
            "HTTPS default must not require IDE".into(),
        ));
    }

    let ide_bins: Vec<&Value> = ide
        .get("targets")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|t| {
                    t.get("kind")
                        .and_then(Value::as_array)
                        .is_some_and(|k| k.iter().any(|v| v.as_str() == Some("bin")))
                })
                .collect()
        })
        .unwrap_or_default();
    if ide_bins.len() != 1
        || ide_bins[0]
            .get("required-features")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            != Some(vec!["cli"])
    {
        return Err(RepoToolError::Violation(
            "IDE binary must require cli".into(),
        ));
    }

    let template = &packages["forge-template"];
    if !feature_list(template, "default").is_empty() {
        return Err(RepoToolError::Violation(
            "Template CLI must not be enabled by default".into(),
        ));
    }
    if !feature_list(template, "cli").is_empty() {
        return Err(RepoToolError::Violation(
            "Template CLI must enable no dependency; its contracts are forge-core modules".into(),
        ));
    }
    for dep in deps_of(template) {
        let kind = dep.get("kind").and_then(Value::as_str).unwrap_or("normal");
        let name = dep.get("name").and_then(Value::as_str).unwrap_or("");
        let optional = dep
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if kind == "normal" && name != "forge-core" && !optional {
            return Err(RepoToolError::Violation(
                "Template CLI contracts must remain optional".into(),
            ));
        }
    }
    let tmpl_bins: Vec<&Value> = template
        .get("targets")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|t| {
                    t.get("kind")
                        .and_then(Value::as_array)
                        .is_some_and(|k| k.iter().any(|v| v.as_str() == Some("bin")))
                })
                .collect()
        })
        .unwrap_or_default();
    if tmpl_bins.len() != 1
        || tmpl_bins[0]
            .get("required-features")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            != Some(vec!["cli"])
    {
        return Err(RepoToolError::Violation(
            "Template binary must require its explicit cli feature".into(),
        ));
    }

    if !feature_list(&packages["forge-local"], "jobs").is_empty()
        || packages["forge-local"]
            .get("features")
            .and_then(|f| f.get("jobs"))
            .is_none()
    {
        return Err(RepoToolError::Violation(
            "Jobs must remain an optional application module.".into(),
        ));
    }
    if feature_list(&packages["forge-terminal"], "jobs") != vec!["forge-local/jobs"] {
        return Err(RepoToolError::Violation(
            "Terminal jobs must explicitly forward the application feature.".into(),
        ));
    }

    // Cycle check
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    for name in packages.keys() {
        visit_dag(name.as_str(), &edges, &mut visiting, &mut visited)?;
    }

    Ok(())
}

fn visit_dag<'a>(
    name: &'a str,
    edges: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    visiting: &mut BTreeSet<&'a str>,
    visited: &mut BTreeSet<&'a str>,
) -> Result<(), RepoToolError> {
    if visiting.contains(name) {
        return Err(RepoToolError::Violation(format!(
            "Dependency cycle at {name}"
        )));
    }
    if visited.contains(name) {
        return Ok(());
    }
    visiting.insert(name);
    if let Some(nexts) = edges.get(name) {
        for &target in nexts {
            visit_dag(target, edges, visiting, visited)?;
        }
    }
    visiting.remove(name);
    visited.insert(name);
    Ok(())
}
