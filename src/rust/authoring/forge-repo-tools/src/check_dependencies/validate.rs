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
        return Err(RepoToolError::Violation(format!(
            "Workspace membership changed under {}: missing {:?}, unexpected {:?}",
            rust_root.display(),
            expected_members
                .difference(&actual_members)
                .collect::<Vec<_>>(),
            actual_members
                .difference(&expected_members)
                .collect::<Vec<_>>()
        )));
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
            let (target_key, _) = packages.get_key_value(target).ok_or_else(|| {
                RepoToolError::Violation(format!("Unknown local dependency: {name} -> {target}"))
            })?;
            edges.entry(name.as_str()).or_default().insert(target_key);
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
    let selected = &packages["forge-local"];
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

    // Cargo tree runs with --no-default-features. Check the published defaults
    // independently so they cannot enable a server, cook or generator unnoticed.
    for name in [
        "forge-ui",
        "forge-ui-web",
        "forge-web-host",
        "forge-portal-web",
        "forge-studio",
        "forge-playtest-web",
        "forge-game-engine",
        "forge-game-scout",
    ] {
        if !feature_list(&packages[name], "default").is_empty() {
            return Err(RepoToolError::Violation(format!(
                "{name} must keep its portable or minimal default feature set empty"
            )));
        }
    }

    let web = &packages["forge-portal-web"];
    validate_portal_mount(web, "studio-mount", "forge-studio", &["relay"])?;
    validate_portal_mount(web, "playtest-mount", "forge-playtest-web", &[])?;
    for dep in deps_of(web) {
        let name = dep.get("name").and_then(Value::as_str).unwrap_or("");
        let normal = dep
            .get("kind")
            .and_then(Value::as_str)
            .is_none_or(|k| k == "normal");
        if normal
            && matches!(
                name,
                "forge-core" | "forge-ide" | "forge-web-host" | "forge-playtest-web" | "sha2"
            )
            && dep.get("optional").and_then(Value::as_bool) != Some(true)
        {
            return Err(RepoToolError::Violation(
                "Native host or asset dependency leaked into the portable Portal default".into(),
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
    if !feature_list(selected, "terminal-jenkins").contains(&"jenkins") {
        return Err(RepoToolError::Violation(
            "The terminal Jenkins client must select the application Jenkins feature.".into(),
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

// A mount uses portable routes at runtime and asset generation at build time.
// A normal-only tree cannot detect a changed build dependency or its feature flags.
fn validate_portal_mount(
    portal: &Value,
    feature: &str,
    package: &str,
    runtime_features: &[&str],
) -> Result<(), RepoToolError> {
    let enabled: BTreeSet<_> = feature_list(portal, feature).into_iter().collect();
    let capability = format!("dep:{package}");
    if enabled != BTreeSet::from(["host", capability.as_str()]) {
        return Err(RepoToolError::Violation(format!(
            "Portal {feature} must enable its host and {package}"
        )));
    }
    for (kind, expected) in [
        ("normal", runtime_features),
        ("build", &["build-assets"][..]),
    ] {
        let declarations: Vec<_> = deps_of(portal)
            .iter()
            .filter(|dep| {
                dep["name"] == package && dep["kind"].as_str().unwrap_or("normal") == kind
            })
            .collect();
        if let [dep] = declarations.as_slice() {
            let features = dep["features"].as_array().map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<BTreeSet<_>>()
            });
            if dep["optional"] == true
                && dep["target"].is_null()
                && features == Some(expected.iter().copied().collect())
            {
                continue;
            }
        }
        return Err(RepoToolError::Violation(format!(
            "Portal {feature} requires one optional {kind} declaration of {package} with features {expected:?}"
        )));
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
