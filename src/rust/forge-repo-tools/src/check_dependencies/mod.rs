//! Workspace dependency DAG, external allowlist, feature isolation, negative fixture,
//! and consumer-profile guard (port of `check_dependencies.py`).

mod fixtures;
mod policy;
mod validate;

pub use policy::ALLOWED_EDGES;
pub use validate::validate_packages;

use crate::error::RepoToolError;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use fixtures::verify_negative_fixtures;
use forge_core::io_client::IoClient;
use policy::{ProfileCheckKind, CONSUMER_PROFILES, LOCAL_FEATURE_PROFILES, WASM_PLAYTEST_PROFILE};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use validate::feature_list;

/// Summary emitted after a passing dependency-guard run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependencyCheckReport {
    pub workspace_packages: usize,
    pub negative_fixtures_rejected: usize,
    pub messages: Vec<String>,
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
    // Inspect target runtime edges only; compile-time proc-macro host crates
    // (such as forge-macros) are governed separately by ALLOWED_EDGES and
    // external_allowlist in validate_packages.
    let mut args = vec![
        "tree",
        "-p",
        package,
        "--edges",
        "normal,no-proc-macro",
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

    for profile in CONSUMER_PROFILES {
        let tree = consumer_tree(proc, rust_root, profile.package, profile.extra_args)?;
        for check in profile.checks {
            let ok = match check.kind {
                ProfileCheckKind::Exact => tree == set_of(check.crates),
                ProfileCheckKind::ExactForgeSubset => forge_subset(&tree) == set_of(check.crates),
                ProfileCheckKind::RequireAll => contains_all(&tree, check.crates),
                ProfileCheckKind::ForbidAny => !intersects(&tree, check.crates),
            };
            if !ok {
                return Err(RepoToolError::Violation(check.message.into()));
            }
        }
    }

    if feature_list(&packages["forge-terminal"], "durable-jobs")
        != vec!["dep:forge-jobs", "dep:ctrlc", "dep:nix"]
    {
        return Err(RepoToolError::Violation(
            "Durable jobs must remain a separate explicit terminal feature".into(),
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
    if !features.contains(r#"forge-clients feature "node""#) {
        return Err(RepoToolError::Violation(
            "Node-only terminal must select its explicit node capability".into(),
        ));
    }

    for (extra, expected) in LOCAL_FEATURE_PROFILES {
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
        let expected_set = set_of(expected);
        if actual != expected_set {
            return Err(RepoToolError::Violation(format!(
                "Application feature mismatch: {actual:?} != {expected_set:?}"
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
mod tests;
