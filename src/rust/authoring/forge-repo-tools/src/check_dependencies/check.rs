//! Workspace dependency, negative-fixture, and consumer-profile guard runner.

use super::fixtures::verify_negative_fixtures;
use super::policy::{
    ConsumerProfile, ProfileCheckKind, CONSUMER_PROFILES, LOCAL_FEATURE_PROFILES,
    WASM_PLAYTEST_PROFILE,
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

fn profile_root<'a>(default: &'a Path, package: &'a Value) -> &'a Path {
    package["workspace_manifest"]
        .as_str()
        .and_then(|p| Path::new(p).parent())
        .unwrap_or(default)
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

pub(super) fn validate_profile(
    profile: &ConsumerProfile,
    tree: &BTreeSet<String>,
) -> Result<(), RepoToolError> {
    if !tree.contains(profile.package) {
        return Err(RepoToolError::Violation(format!(
            "Missing root package {} in resolved consumer profile {:?}",
            profile.package, profile.extra_args
        )));
    }
    for check in profile.checks {
        let expected = set_of(check.crates);
        let actual = match check.kind {
            ProfileCheckKind::ExactForgeSubset => tree
                .iter()
                .filter(|n| n.starts_with("forge-"))
                .cloned()
                .collect(),
            _ => tree.clone(),
        };
        let mut missing = Vec::new();
        let mut unexpected = Vec::new();
        match check.kind {
            ProfileCheckKind::Exact | ProfileCheckKind::ExactForgeSubset => {
                missing.extend(expected.difference(&actual));
                unexpected.extend(actual.difference(&expected));
            }
            ProfileCheckKind::RequireAll => missing.extend(expected.difference(&actual)),
            ProfileCheckKind::ForbidAny => unexpected.extend(actual.intersection(&expected)),
        }
        if !missing.is_empty() || !unexpected.is_empty() {
            return Err(RepoToolError::Violation(format!(
                "{} {:?}: {} (missing {missing:?}, unexpected {unexpected:?})",
                profile.package, profile.extra_args, check.message
            )));
        }
    }
    Ok(())
}

pub(super) const PORTABLE_WEB_PACKAGES: &[&str] =
    &["forge-ui-web", "forge-portal-web", "forge-studio"];

pub(super) fn verify_wasm_delta<P>(
    proc: &P,
    rust_root: &Path,
    package: &str,
    delta: &[&str],
) -> Result<(), RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let native = consumer_tree(proc, rust_root, package, &[])?;
    let wasm = consumer_tree(
        proc,
        rust_root,
        package,
        &["--target", "wasm32-unknown-unknown"],
    )?;
    let added = wasm.difference(&native).cloned().collect::<BTreeSet<_>>();
    let removed = native.difference(&wasm).collect::<Vec<_>>();
    if !native.contains(package) || added != set_of(delta) || !removed.is_empty() {
        return Err(RepoToolError::Violation(format!(
            "{package} WASM must add exactly {delta:?} to its native profile (added {added:?}, removed {removed:?})"
        )));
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
    check_packages(proc, rust_root, packages)
}

pub(crate) fn check_packages<P>(
    proc: &P,
    rust_root: &Path,
    packages: BTreeMap<String, Value>,
) -> Result<DependencyCheckReport, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    if packages.is_empty() {
        return Err(RepoToolError::Violation(format!(
            "vacuous scan: 0 workspace packages found under {}",
            rust_root.display()
        )));
    }

    validate_packages(&packages, rust_root)?;
    let rejected = verify_negative_fixtures(&packages, rust_root)?;

    for profile in CONSUMER_PROFILES {
        let package = packages.get(profile.package).ok_or_else(|| {
            RepoToolError::Violation(format!(
                "Unknown consumer profile package {}",
                profile.package
            ))
        })?;
        let root = profile_root(rust_root, package);
        let tree = consumer_tree(proc, root, profile.package, profile.extra_args)?;
        validate_profile(profile, &tree)?;
    }

    if feature_list(&packages["forge-local"], "durable-jobs")
        != vec!["dep:forge-jobs", "dep:ctrlc", "dep:nix"]
    {
        return Err(RepoToolError::Violation(
            "Durable jobs must remain a separate explicit terminal feature".into(),
        ));
    }

    for &name in PORTABLE_WEB_PACKAGES {
        verify_wasm_delta(proc, profile_root(rust_root, &packages[name]), name, &[])?;
    }
    verify_wasm_delta(
        proc,
        profile_root(rust_root, &packages["forge-playtest-web"]),
        "forge-playtest-web",
        WASM_PLAYTEST_PROFILE,
    )?;

    let rust_root = profile_root(rust_root, &packages["forge-local"]);
    let features = run_cargo(
        proc,
        rust_root,
        &[
            "tree",
            "-p",
            "forge-local",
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
        let mut args = vec!["tree", "-p", "forge-local", "--no-default-features"];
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
            format!("PASS: {} workspace packages satisfy the direct dependency policy and acyclic package graph", packages.len()),
            format!("PASS: {rejected} in-memory negative architecture fixtures rejected"),
            format!("PASS: {} independently resolved consumer profiles", CONSUMER_PROFILES.len()),
            "PASS: UI, Portal and Studio have zero WASM expansion; playtest adds the engine and digest verifier".into(),
            "PASS: node-only terminal omits native disk and process capabilities".into(),
        ],
    })
}
