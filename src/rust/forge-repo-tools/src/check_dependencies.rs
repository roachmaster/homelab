//! Workspace dependency DAG, external allowlist, feature isolation, negative fixture,
//! and consumer-profile guard (port of `check_dependencies.py`).

use crate::error::RepoToolError;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

/// Local crate-to-crate dependency allowlist: `(source, target, kind)`.
pub const ALLOWED_EDGES: &[(&str, &str, &str)] = &[
    ("forge-ci-verifier", "forge-core", "normal"),
    ("forge-ci-verifier", "forge-jenkins", "normal"),
    ("forge-ci-verifier", "forge-scene", "dev"),
    ("forge-jenkins", "forge-core", "normal"),
    ("forge-jenkins", "forge-process", "normal"),
    ("forge-jenkins", "forge-process", "dev"),
    ("forge-usage", "forge-core", "normal"),
    ("forge-portal-release-actor", "forge-core", "normal"),
    ("forge-portal-release-actor", "forge-jenkins", "normal"),
    ("forge-portal-release-actor", "forge-process", "normal"),
    ("forge-portal-release-actor", "forge-process", "dev"),
    ("forge-portal-release-actor", "forge-scene", "dev"),
    ("forge-agent-driver", "forge-core", "normal"),
    ("forge-agent-driver", "forge-process", "normal"),
    ("forge-agent-driver", "forge-process", "dev"),
    ("forge-agent-driver", "forge-scene", "dev"),
    ("forge-services", "forge-core", "normal"),
    ("forge-services", "forge-process", "normal"),
    ("forge-services", "forge-process", "dev"),
    ("forge-services", "forge-scene", "dev"),
    ("forge-studio", "forge-core", "normal"),
    ("forge-studio", "forge-process", "normal"),
    ("forge-studio", "forge-process", "dev"),
    ("forge-studio", "forge-scene", "dev"),
    ("forge-clients", "forge-core", "normal"),
    ("forge-clients", "forge-macros", "normal"),
    ("forge-process", "forge-clients", "normal"),
    ("forge-process", "forge-core", "normal"),
    ("forge-mcp-db", "forge-core", "normal"),
    ("forge-ide-web", "forge-ide-ui", "normal"),
    ("forge-ide-web", "forge-core", "normal"),
    ("forge-ide-web", "forge-template", "normal"),
    ("forge-ide-web", "forge-game-runtime", "normal"),
    ("forge-ide-web-host", "forge-core", "normal"),
    ("forge-ide-web-host", "forge-ide", "normal"),
    ("forge-ide-web-host", "forge-ide-ui", "normal"),
    ("forge-ide-web-host", "forge-remote", "normal"),
    ("forge-ide-web-host", "forge-remote-https", "normal"),
    ("forge-ide-web-host", "forge-ide-ui", "build"),
    ("forge-ide-web-host", "forge-scene", "dev"),
    ("forge-jobs", "forge-core", "normal"),
    ("forge-foundation", "forge-core", "normal"),
    ("forge-scene", "forge-template", "normal"),
    ("forge-scene", "forge-mcp-db", "dev"),
    ("forge-scene", "forge-core", "dev"),
    ("forge-scene", "forge-foundation", "dev"),
    ("forge-scene", "forge-jobs", "dev"),
    ("forge-scene", "forge-jenkins", "dev"),
    ("forge-scene", "forge-local", "dev"),
    ("forge-scene", "forge-mcp", "dev"),
    ("forge-scene", "forge-mcp-host", "dev"),
    ("forge-scene", "forge-system", "dev"),
    ("forge-scene", "forge-work-worker", "dev"),
    ("forge-scene", "forge-work", "dev"),
    ("forge-scene", "forge-work-publication", "dev"),
    ("forge-scene", "forge-usage", "dev"),
    ("forge-scene", "forge-repo-tools", "dev"),
    ("forge-scene", "forge-clients", "dev"),
    ("forge-scene", "forge-process", "dev"),
    ("forge-agent", "forge-core", "normal"),
    ("forge-agent", "forge-system", "normal"),
    ("forge-agent", "forge-ide", "normal"),
    ("forge-agent", "forge-remote", "normal"),
    ("forge-agent", "forge-remote-https", "normal"),
    ("forge-remote", "forge-core", "normal"),
    ("forge-remote-https", "forge-remote", "normal"),
    ("forge-remote-https", "forge-core", "normal"),
    ("forge-remote-https", "forge-ide", "normal"),
    ("forge-remote-https", "forge-system", "dev"),
    ("forge-remote-https", "forge-core", "dev"),
    ("forge-ide", "forge-core", "normal"),
    ("forge-ide", "forge-remote", "normal"),
    ("forge-template", "forge-core", "normal"),
    ("forge-template", "forge-core", "dev"),
    ("forge-macros", "forge-template", "normal"),
    ("forge-system", "forge-clients", "normal"),
    ("forge-system", "forge-core", "normal"),
    ("forge-local", "forge-jenkins", "normal"),
    ("forge-local", "forge-core", "normal"),
    ("forge-local", "forge-system", "normal"),
    ("forge-terminal", "forge-jenkins", "normal"),
    ("forge-terminal", "forge-local", "normal"),
    ("forge-terminal", "forge-core", "normal"),
    ("forge-terminal", "forge-jobs", "normal"),
    ("forge-mcp", "forge-core", "normal"),
    ("forge-mcp-host", "forge-core", "normal"),
    ("forge-mcp-host", "forge-mcp", "normal"),
    ("forge-postgres", "forge-mcp-db", "dev"),
    ("forge-postgres", "forge-scene", "dev"),
    ("forge-postgres", "forge-core", "normal"),
    ("forge-postgres", "forge-process", "normal"),
    ("forge-postgres", "forge-process", "dev"),
    ("forge-postgres", "forge-work", "normal"),
    ("forge-postgres", "forge-work-worker", "normal"),
    ("forge-postgres", "forge-work-publication", "normal"),
    ("forge-postgres", "forge-jenkins", "normal"),
    ("forge-postgres", "forge-usage", "normal"),
    ("forge-work", "forge-core", "normal"),
    ("forge-work-worker", "forge-core", "normal"),
    ("forge-work-worker", "forge-process", "normal"),
    ("forge-work-worker", "forge-process", "dev"),
    ("forge-work-worker", "forge-usage", "normal"),
    ("forge-work-worker", "forge-jenkins", "normal"),
    ("forge-work-publication", "forge-core", "normal"),
    ("forge-work-publication", "forge-process", "normal"),
    ("forge-work-publication", "forge-process", "dev"),
    ("forge-work-publication", "forge-work", "normal"),
    ("forge-work-publication", "forge-work-worker", "normal"),
    ("forge-work-publication", "forge-jenkins", "normal"),
    ("forge-host", "forge-core", "normal"),
    ("forge-host", "forge-work", "normal"),
    ("forge-host", "forge-work-worker", "normal"),
    ("forge-host", "forge-work-publication", "normal"),
    ("forge-host", "forge-jenkins", "normal"),
    ("forge-host", "forge-usage", "normal"),
    ("forge-host", "forge-postgres", "normal"),
    ("forge-host", "forge-postgres", "dev"),
    ("forge-host", "forge-work", "dev"),
    ("forge-host", "forge-scene", "dev"),
    ("forge-design-forge", "forge-core", "normal"),
    ("forge-design-forge", "forge-scene", "dev"),
    ("forge-doc-tools", "forge-core", "normal"),
    ("forge-doc-tools", "forge-process", "normal"),
    ("forge-doc-tools", "forge-process", "dev"),
    ("forge-doc-tools", "forge-scene", "dev"),
    ("forge-asset-cook", "forge-core", "normal"),
    ("forge-asset-cook", "forge-process", "normal"),
    ("forge-asset-cook", "forge-process", "dev"),
    ("forge-asset-cook", "forge-scene", "dev"),
    ("forge-repo-tools", "forge-core", "normal"),
    ("forge-repo-tools", "forge-process", "normal"),
    ("forge-repo-tools", "forge-process", "dev"),
];

const WORKSPACE_MEMBERS: &[&str] = &[
    "forge-ci-verifier",
    "forge-jenkins",
    "forge-usage",
    "forge-agent-driver",
    "forge-services",
    "forge-portal-release-actor",
    "forge-studio",
    "forge-mcp-db",
    "forge-ide-ui",
    "forge-ide-web",
    "forge-ide-web-host",
    "forge-game-runtime",
    "forge-jobs",
    "forge-core",
    "forge-clients",
    "forge-process",
    "forge-foundation",
    "forge-scene",
    "forge-agent",
    "forge-remote",
    "forge-remote-https",
    "forge-ide",
    "forge-template",
    "forge-macros",
    "forge-system",
    "forge-local",
    "forge-terminal",
    "forge-mcp",
    "forge-mcp-host",
    "forge-postgres",
    "forge-work",
    "forge-work-worker",
    "forge-work-publication",
    "forge-host",
    "forge-design-forge",
    "forge-doc-tools",
    "forge-asset-cook",
    "forge-repo-tools",
];

fn external_allowed(pkg: &str, kind: &str) -> &'static [&'static str] {
    match (kind, pkg) {
        ("normal", "forge-ci-verifier") => &["serde", "serde_json", "sha2", "uuid", "nix", "ctrlc"],
        ("normal", "forge-jenkins") => &[
            "serde",
            "serde_json",
            "sha2",
            "url",
            "base64",
            "ureq",
            "nix",
            "serde_yaml_ng",
        ],
        ("normal", "forge-usage") => &["serde", "serde_json", "sha2"],
        ("normal", "forge-agent-driver") => &["serde", "serde_json", "serde_yaml_ng", "nix"],
        ("normal", "forge-services") => &["serde", "serde_yaml_ng", "nix"],
        ("normal", "forge-portal-release-actor") => &["serde_json", "sha2", "nix"],
        ("normal", "forge-studio") => &[
            "serde",
            "serde_json",
            "sha2",
            "tokio",
            "tokio-postgres",
            "uuid",
        ],
        ("normal", "forge-mcp-db") => &[
            "serde_json",
            "sha2",
            "base64",
            "tokio",
            "tokio-postgres",
            "rusqlite",
            "nix",
            "uuid",
            "chrono",
        ],
        ("normal", "forge-host") => &["serde_json", "ctrlc", "ureq"],
        ("normal", "forge-ide-ui") => &["serde"],
        ("normal", "forge-terminal") => &["ctrlc", "nix", "serde", "serde_json"],
        ("normal", "forge-jobs") => &["cap-std", "serde", "serde_json"],
        ("normal", "forge-scene") => &["serde", "serde_json", "serde_yaml_ng"],
        ("normal", "forge-ide-web") => &["serde", "serde_json", "serde_yaml_ng", "sha2"],
        ("normal", "forge-ide-web-host") => &[
            "serde",
            "serde_json",
            "httparse",
            "getrandom",
            "subtle",
            "sha2",
            "ctrlc",
            "hyper",
            "hyper-util",
            "http-body-util",
            "tokio",
        ],
        ("normal", "forge-agent") => &["serde", "serde_json", "ctrlc"],
        ("normal", "forge-remote-https") => &[
            "hyper",
            "hyper-util",
            "http-body-util",
            "tokio",
            "tokio-rustls",
            "rustls",
            "serde",
            "serde_json",
        ],
        ("normal", "forge-ide") => &[
            "cap-std",
            "cap-fs-ext",
            "syn",
            "proc-macro2",
            "quote",
            "serde",
            "serde_yaml_ng",
            "sha2",
            "nix",
            "serde_json",
        ],
        ("normal", "forge-mcp") => &["serde", "serde_json"],
        ("normal", "forge-mcp-host") => &[
            "tokio",
            "rmcp",
            "serde",
            "serde_json",
            "reqwest",
            "tokio-postgres",
            "uuid",
            "axum",
        ],
        ("normal", "forge-postgres") => &[
            "bytes",
            "futures-util",
            "chrono",
            "nix",
            "serde_json",
            "sha2",
            "tokio",
            "tokio-postgres",
            "uuid",
        ],
        ("normal", "forge-work") => &["serde_json", "sha2", "uuid"],
        ("normal", "forge-clients") => &["nix"],
        ("normal", "forge-work-worker") => &["serde_json", "sha2", "uuid", "nix"],
        ("normal", "forge-work-publication") => &[
            "serde",
            "serde_json",
            "sha2",
            "uuid",
            "base64",
            "rustpython-parser",
        ],
        ("normal", "forge-design-forge") => &["serde", "serde_json", "ureq"],
        ("normal", "forge-doc-tools") => &["serde", "serde_json", "sha2"],
        ("normal", "forge-asset-cook") => &["serde", "serde_json", "sha2"],
        ("normal", "forge-repo-tools") => &[
            "proc-macro2",
            "quote",
            "serde",
            "serde_json",
            "serde_yaml_ng",
            "sha2",
            "syn",
        ],
        ("normal", "forge-macros") => &["proc-macro2", "quote", "syn", "serde_yaml_ng"],
        ("dev", "forge-macros") => &["trybuild"],
        ("dev", "forge-scene") => &["uuid", "tokio"],
        ("dev", "forge-ide-ui") => &["serde_json"],
        ("dev", "forge-ide-web-host") => &["rcgen"],
        ("dev", "forge-agent") => &["rcgen", "nix", "rustls"],
        ("dev", "forge-remote-https") => &["rcgen"],
        ("build", "forge-ide-web-host") => &["serde", "serde_json", "sha2"],
        _ => &[],
    }
}

const WASM_PLAYTEST_PROFILE: &[&str] = &[
    "forge-game-runtime",
    "sha2",
    "cfg-if",
    "digest",
    "block-buffer",
    "generic-array",
    "typenum",
    "crypto-common",
];

/// Summary emitted after a passing dependency-guard run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependencyCheckReport {
    pub workspace_packages: usize,
    pub negative_fixtures_rejected: usize,
    pub messages: Vec<String>,
}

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

fn canonical_or_normalized(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| normalize_path(path))
}

fn feature_list<'a>(pkg: &'a Value, feature: &str) -> Vec<&'a str> {
    pkg.get("features")
        .and_then(|f| f.get(feature))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn deps_of(pkg: &Value) -> &[Value] {
    pkg.get("dependencies")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn find_dep<'a>(pkg: &'a Value, name: &str) -> Option<&'a Value> {
    deps_of(pkg)
        .iter()
        .find(|d| d.get("name").and_then(Value::as_str) == Some(name))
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
            let expected_path = canonical_or_normalized(&rust_root.join(target));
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
    let jenkins = &packages["forge-jenkins"];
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
    if !find_dep(jenkins, "forge-process")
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
        if !find_dep(selected, "forge-jenkins")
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

fn verify_negative_fixtures(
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
                "name": "forge-system",
                "kind": null,
                "path": rust_root.join("forge-system").to_string_lossy(),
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
        bad.get_mut("forge-terminal").unwrap()["features"]["jobs"] = json!(["forge-system/disk"]);
        fixtures.push(("incorrect jobs forwarding", bad));
    }
    {
        let mut bad = packages.clone();
        bad.get_mut("forge-template").unwrap()["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": "forge-system",
                "kind": null,
                "path": rust_root.join("forge-system").to_string_lossy(),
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

fn run_cargo<P>(proc: &P, rust_root: &Path, args: &[&str]) -> Result<String, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut full: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    full.push("--manifest-path".into());
    full.push(rust_root.join("Cargo.toml").to_string_lossy().into_owned());
    full.push("--offline".into());
    full.push("--locked".into());
    let resp = proc.execute(RepoProcRequest::captured("cargo", full))?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "cargo {} failed (exit {}): {}",
            args.join(" "),
            resp.exit_code,
            resp.stderr_str().trim()
        )));
    }
    Ok(resp.stdout_str())
}

fn consumer_tree<P>(
    proc: &P,
    rust_root: &Path,
    package: &str,
    extra: &[&str],
) -> Result<BTreeSet<String>, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut args = vec![
        "tree",
        "-p",
        package,
        "--edges",
        "normal",
        "--prefix",
        "none",
        "--format",
        "{p}",
        "--no-default-features",
    ];
    args.extend_from_slice(extra);
    let out = run_cargo(proc, rust_root, &args)?;
    Ok(out
        .lines()
        .filter_map(|line| line.split_whitespace().next().map(String::from))
        .collect())
}

fn set_of(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn intersects(a: &BTreeSet<String>, b: &[&str]) -> bool {
    b.iter().any(|x| a.contains(*x))
}

fn contains_all(a: &BTreeSet<String>, b: &[&str]) -> bool {
    b.iter().all(|x| a.contains(*x))
}

fn forge_subset(tree: &BTreeSet<String>) -> BTreeSet<String> {
    tree.iter()
        .filter(|n| n.starts_with("forge-"))
        .cloned()
        .collect()
}

/// Run the full workspace dependency, negative-fixture, and consumer-profile guard.
pub fn check_dependencies<P>(
    proc: &P,
    rust_root: &Path,
) -> Result<DependencyCheckReport, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let meta_json = run_cargo(
        proc,
        rust_root,
        &["metadata", "--format-version", "1", "--no-deps"],
    )?;
    let meta: Value = serde_json::from_str(&meta_json)
        .map_err(|e| RepoToolError::Parse(format!("cargo metadata JSON: {e}")))?;
    let mut packages = BTreeMap::new();
    for pkg in meta["packages"]
        .as_array()
        .ok_or_else(|| RepoToolError::Parse("cargo metadata missing packages array".into()))?
    {
        let name = pkg["name"]
            .as_str()
            .ok_or_else(|| RepoToolError::Parse("package missing name".into()))?
            .to_string();
        packages.insert(name, pkg.clone());
    }
    if packages.is_empty() {
        return Err(RepoToolError::Violation(format!(
            "vacuous scan: 0 workspace packages found under {}",
            rust_root.display()
        )));
    }

    validate_packages(&packages, rust_root)?;
    let rejected = verify_negative_fixtures(&packages, rust_root)?;

    if consumer_tree(proc, rust_root, "forge-template", &[])?
        != set_of(&["forge-template", "forge-core"])
    {
        return Err(RepoToolError::Violation(
            "Renderer public assembly must depend only on the forge-core contracts".into(),
        ));
    }
    if consumer_tree(proc, rust_root, "forge-template", &["--features", "cli"])?
        != set_of(&["forge-template", "forge-core"])
    {
        return Err(RepoToolError::Violation(
            "Template CLI must add no crate beyond the core contracts".into(),
        ));
    }

    let ide_default = consumer_tree(proc, rust_root, "forge-ide", &[])?;
    let ide_cli = consumer_tree(proc, rust_root, "forge-ide", &["--features", "cli"])?;
    if intersects(&ide_default, &["serde", "serde_yaml_ng"]) {
        return Err(RepoToolError::Violation(
            "IDE default library includes presentation".into(),
        ));
    }
    if !contains_all(&ide_default, &["syn", "cap-std", "cap-fs-ext"]) {
        return Err(RepoToolError::Violation(
            "IDE lacks real parser/rooted native boundary".into(),
        ));
    }
    if !ide_cli.contains("serde_yaml_ng") {
        return Err(RepoToolError::Violation(
            "IDE CLI lacks required YAML contract".into(),
        ));
    }
    if forge_subset(&ide_default) != set_of(&["forge-ide", "forge-core"]) {
        return Err(RepoToolError::Violation(
            "IDE default has unexpected Forge dependencies".into(),
        ));
    }

    let remote = consumer_tree(proc, rust_root, "forge-remote", &[])?;
    if remote != set_of(&["forge-remote", "forge-core"]) {
        return Err(RepoToolError::Violation(
            "Remote conversation port includes a transport/codec or implementation".into(),
        ));
    }

    let https = consumer_tree(proc, rust_root, "forge-remote-https", &[])?;
    if !contains_all(&https, &["rustls", "hyper", "tokio", "serde_json"])
        || https.contains("rcgen")
        || intersects(&https, &["forge-system", "forge-ide", "forge-agent"])
    {
        return Err(RepoToolError::Violation(
            "HTTPS normal profile must own TLS/HTTP only; identity issuance/system clients stay dev-only".into(),
        ));
    }

    let ide_remote = consumer_tree(proc, rust_root, "forge-ide", &["--features", "remote"])?;
    if !ide_remote.contains("forge-remote")
        || intersects(
            &ide_remote,
            &[
                "serde_json",
                "rustls",
                "hyper",
                "forge-agent",
                "serde_yaml_ng",
            ],
        )
    {
        return Err(RepoToolError::Violation(
            "IDE remote contract must remain transport and presentation free".into(),
        ));
    }

    let agent = consumer_tree(proc, rust_root, "forge-agent", &[])?;
    if !contains_all(&agent, &["forge-ide", "forge-remote-https", "ctrlc"]) {
        return Err(RepoToolError::Violation(
            "Agent must explicitly select its capabilities".into(),
        ));
    }

    let portable = consumer_tree(proc, rust_root, "forge-ide-ui", &[])?;
    let web_native = consumer_tree(proc, rust_root, "forge-ide-web", &[])?;
    let wasm = consumer_tree(
        proc,
        rust_root,
        "forge-ide-web",
        &["--target", "wasm32-unknown-unknown"],
    )?;
    let mut expected_wasm = web_native.clone();
    expected_wasm.extend(WASM_PLAYTEST_PROFILE.iter().map(|s| (*s).to_string()));
    if intersects(&web_native, &["forge-game-runtime", "sha2"]) || wasm != expected_wasm {
        return Err(RepoToolError::Violation(
            "Only the playtest runtime and digest verifier may expand the default WASM profile"
                .into(),
        ));
    }
    let portable_and_web: BTreeSet<String> = portable.union(&web_native).cloned().collect();
    let portable_and_wasm: BTreeSet<String> = portable.union(&wasm).cloned().collect();
    if portable_and_web
        .iter()
        .any(|n| n.starts_with("forge-") && n != "forge-ide-ui" && n != "forge-ide-web")
        || intersects(
            &portable_and_wasm,
            &["cap-std", "tokio", "rustls", "serde_yaml_ng"],
        )
    {
        return Err(RepoToolError::Violation(
            "Portable UI/WASM includes native/parser/generator dependencies".into(),
        ));
    }

    let local_expected = set_of(&[
        "forge-core",
        "forge-clients",
        "forge-system",
        "forge-local",
        "forge-terminal",
    ]);
    for extra in [
        &[][..],
        &["--features", "disk"][..],
        &["--features", "jobs"][..],
    ] {
        if consumer_tree(proc, rust_root, "forge-terminal", extra)? != local_expected {
            return Err(RepoToolError::Violation(
                "Local terminal consumer has unexpected package dependencies".into(),
            ));
        }
    }

    if feature_list(&packages["forge-terminal"], "durable-jobs")
        != vec!["dep:forge-jobs", "dep:ctrlc", "dep:nix"]
    {
        return Err(RepoToolError::Violation(
            "Durable jobs must remain a separate explicit terminal feature".into(),
        ));
    }

    for (is_all, extra) in [
        (false, &["--features", "durable-jobs"][..]),
        (true, &["--all-features"][..]),
    ] {
        let tree = consumer_tree(proc, rust_root, "forge-terminal", extra)?;
        let mut expected_forge = local_expected.clone();
        expected_forge.insert("forge-jobs".into());
        if is_all {
            expected_forge.insert("forge-jenkins".into());
        }
        if forge_subset(&tree) != expected_forge {
            return Err(RepoToolError::Violation(
                "Durable jobs terminal consumer has unexpected Forge dependencies".into(),
            ));
        }
        if !contains_all(&tree, &["ctrlc", "nix"]) {
            return Err(RepoToolError::Violation(
                "Durable terminal must select native operator and worker shutdown adapters".into(),
            ));
        }
    }

    if consumer_tree(proc, rust_root, "forge-jenkins", &[])?.contains("ureq") {
        return Err(RepoToolError::Violation(
            "Jenkins default library unexpectedly requires native HTTP".into(),
        ));
    }
    let jenkins_tree = consumer_tree(
        proc,
        rust_root,
        "forge-terminal",
        &["--features", "jenkins"],
    )?;
    if !contains_all(&jenkins_tree, &["forge-jenkins", "ureq"]) {
        return Err(RepoToolError::Violation(
            "Selected Jenkins terminal must include its chosen HTTP adapter".into(),
        ));
    }
    let mut expected_jenkins_forge = local_expected.clone();
    expected_jenkins_forge.insert("forge-jenkins".into());
    if forge_subset(&jenkins_tree) != expected_jenkins_forge {
        return Err(RepoToolError::Violation(
            "Jenkins terminal changed unrelated Forge dependency edges".into(),
        ));
    }

    let features = run_cargo(
        proc,
        rust_root,
        &[
            "tree",
            "-p",
            "forge-terminal",
            "--no-default-features",
            "--edges",
            "features",
            "--prefix",
            "none",
        ],
    )?;
    if features.contains(r#"forge-system feature "disk""#)
        || features.contains(r#"forge-system feature "default""#)
        || features.contains(r#"forge-clients feature "disk""#)
        || features.contains(r#"forge-clients feature "process""#)
    {
        return Err(RepoToolError::Violation(
            "Node-only terminal unexpectedly includes native disk module".into(),
        ));
    }
    if !features.contains(r#"forge-system feature "node""#) {
        return Err(RepoToolError::Violation(
            "Node-only terminal must select its explicit node capability".into(),
        ));
    }

    for (extra, expected) in [
        (&[][..], set_of(&[])),
        (&["--features", "jobs"][..], set_of(&["jobs"])),
        (&["--features", "disk"][..], set_of(&["disk"])),
    ] {
        let mut args = vec!["tree", "-p", "forge-terminal", "--no-default-features"];
        args.extend_from_slice(extra);
        args.extend_from_slice(&[
            "--edges", "normal", "--prefix", "none", "--format", "{p}|{f}",
        ]);
        let tree = run_cargo(proc, rust_root, &args)?;
        let local_line = tree
            .lines()
            .find(|l| l.starts_with("forge-local "))
            .ok_or_else(|| {
                RepoToolError::Violation("forge-local missing from terminal tree".into())
            })?;
        let actual: BTreeSet<String> = local_line
            .split_once('|')
            .map(|(_, f)| {
                f.split(',')
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        if actual != expected {
            return Err(RepoToolError::Violation(format!(
                "Application feature mismatch: {actual:?} != {expected:?}"
            )));
        }
    }

    Ok(DependencyCheckReport {
        workspace_packages: packages.len(),
        negative_fixtures_rejected: rejected,
        messages: vec![
            format!("PASS: {rejected} in-memory negative architecture fixtures rejected"),
            "PASS: remote typed port is transport-free; HTTPS is absent from existing local/IDE/template consumers".into(),
            "PASS: optional IDE parser/rooted native client isolated; YAML/CLI absent from library default".into(),
            "PASS: one contract core + optional system clients + local application/terminal; local allowed DAG".into(),
            "PASS: renderer default exposes only forge-core assembly; opt-in CLI adds no crate; terminal omits it".into(),
            "PASS: node-only terminal omits disk/jobs; jobs-only omits disk".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::MemoryRepoProcess;

    #[test]
    fn empty_packages_fail_as_vacuous_scan() {
        let proc = MemoryRepoProcess::default();
        proc.push_response(0, br#"{"packages":[]}"#, b"");
        let err = check_dependencies(&proc, Path::new("/empty")).unwrap_err();
        assert!(err.to_string().contains("vacuous scan"), "got: {err}");
    }
}
