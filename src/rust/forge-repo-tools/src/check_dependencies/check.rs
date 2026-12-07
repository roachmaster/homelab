//! Workspace dependency, negative-fixture, and consumer-profile guard runner.

use super::fixtures::verify_negative_fixtures;
use super::policy::{
    ProfileCheckKind, CONSUMER_PROFILES, LOCAL_FEATURE_PROFILES, WASM_PLAYTEST_PROFILE,
};
use super::validate::{feature_list, validate_packages};
use crate::error::RepoToolError;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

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

/// Declarative rule governing `--target wasm32-unknown-unknown` dependency
/// expansion for a workspace crate when present in workspace metadata.
#[derive(Clone, Copy, Debug)]
pub(super) struct WasmExpansionRule<'a> {
    pub package: &'a str,
    pub allowed_delta: &'a [&'a str],
    pub forbidden_native: &'a [&'a str],
    pub require_cdylib: bool,
    pub violation_message: &'a str,
}

/// Crates that must have zero WASM dependency expansion (`wasm_tree == native_tree`)
/// whenever present as WASM web crates in the active workspace policy.
///
/// `forge-studio` currently exists as a native server crate (`crate_types = ["lib"]`,
/// no `cdylib`), so `require_cdylib: true` skips the native service cleanly while
/// enforcing zero WASM expansion if a `cdylib` `forge-studio` (or `forge-studio-web`)
/// crate is introduced in Wave 1.
pub(super) const ZERO_WASM_EXPANSION_RULES: &[WasmExpansionRule<'static>] = &[
    WasmExpansionRule {
        package: "forge-ui-web",
        allowed_delta: &[],
        forbidden_native: &[],
        require_cdylib: false,
        violation_message: "forge-ui-web must have zero WASM dependency expansion",
    },
    WasmExpansionRule {
        package: "forge-portal-web",
        allowed_delta: &[],
        forbidden_native: &[],
        require_cdylib: false,
        violation_message: "forge-portal-web must have zero WASM dependency expansion",
    },
    WasmExpansionRule {
        package: "forge-studio-web",
        allowed_delta: &[],
        forbidden_native: &[],
        require_cdylib: false,
        violation_message: "forge-studio-web must have zero WASM dependency expansion",
    },
    WasmExpansionRule {
        package: "forge-studio",
        allowed_delta: &[],
        forbidden_native: &[],
        require_cdylib: true,
        violation_message: "forge-studio must have zero WASM dependency expansion",
    },
];

fn package_has_cdylib(pkg: &Value) -> bool {
    pkg.get("targets")
        .and_then(Value::as_array)
        .is_some_and(|targets| {
            targets.iter().any(|t| {
                t.get("crate_types")
                    .and_then(Value::as_array)
                    .is_some_and(|types| types.iter().any(|ct| ct.as_str() == Some("cdylib")))
            })
        })
}

pub(super) fn playtest_wasm_rule(
    packages: &BTreeMap<String, Value>,
) -> Option<WasmExpansionRule<'static>> {
    let package = if packages.contains_key("forge-playtest-web") {
        "forge-playtest-web"
    } else if packages.contains_key("forge-ide-web") {
        "forge-ide-web"
    } else {
        return None;
    };
    Some(WasmExpansionRule {
        package,
        allowed_delta: WASM_PLAYTEST_PROFILE,
        forbidden_native: &["forge-game-runtime", "sha2"],
        require_cdylib: false,
        violation_message:
            "Only the playtest runtime and digest verifier may expand the default WASM profile",
    })
}

/// Resolved native and `wasm32-unknown-unknown` dependency trees for one crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WasmTrees {
    pub native: BTreeSet<String>,
    pub wasm: BTreeSet<String>,
}

pub(super) fn verify_wasm_expansion_rule<P>(
    proc: &P,
    rust_root: &Path,
    packages: &BTreeMap<String, Value>,
    rule: WasmExpansionRule<'_>,
) -> Result<Option<WasmTrees>, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let Some(pkg) = packages.get(rule.package) else {
        return Ok(None);
    };
    if rule.require_cdylib && !package_has_cdylib(pkg) {
        return Ok(None);
    }
    let native = consumer_tree(proc, rust_root, rule.package, &[])?;
    let wasm = consumer_tree(
        proc,
        rust_root,
        rule.package,
        &["--target", "wasm32-unknown-unknown"],
    )?;
    let mut expected_wasm = native.clone();
    expected_wasm.extend(rule.allowed_delta.iter().map(|s| (*s).to_string()));
    if intersects(&native, rule.forbidden_native) || wasm != expected_wasm {
        return Err(RepoToolError::Violation(rule.violation_message.into()));
    }
    Ok(Some(WasmTrees { native, wasm }))
}

pub(super) fn verify_zero_wasm_expansion_rules<P>(
    proc: &P,
    rust_root: &Path,
    packages: &BTreeMap<String, Value>,
    rules: &[WasmExpansionRule<'_>],
) -> Result<(), RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    for &rule in rules {
        verify_wasm_expansion_rule(proc, rust_root, packages, rule)?;
    }
    Ok(())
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

    verify_zero_wasm_expansion_rules(proc, rust_root, &packages, ZERO_WASM_EXPANSION_RULES)?;

    if let Some(playtest_rule) = playtest_wasm_rule(&packages) {
        let portable =
            if playtest_rule.package == "forge-ide-web" && packages.contains_key("forge-ide-ui") {
                Some(consumer_tree(proc, rust_root, "forge-ide-ui", &[])?)
            } else {
                None
            };
        let Some(WasmTrees {
            native: web_native,
            wasm,
        }) = verify_wasm_expansion_rule(proc, rust_root, &packages, playtest_rule)?
        else {
            unreachable!("playtest_wasm_rule only selects a present non-cdylib-gated package");
        };
        if let Some(portable) = portable {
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
        } else if intersects(&wasm, &["cap-std", "tokio", "rustls", "serde_yaml_ng"]) {
            return Err(RepoToolError::Violation(
                "Portable UI/WASM includes native/parser/generator dependencies".into(),
            ));
        }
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
    if features.contains(r#"forge-clients feature "disk""#)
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
