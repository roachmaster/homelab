//! Stage-1 static reachability guard (`boot-check.yaml` + contracts + charts + Rust AST).
//!
//! Fails closed when:
//! 1. A dispatch destination or JetStream consumer declared in contracts or Helm
//!    charts has no non-`#[cfg(test)]` caller reachable from a production binary
//!    (HIST-20261211-03 test-only DLQ consumer failure mode).
//! 2. A production `PreparedGroup` or `Bridge` registrar is never booted from any
//!    production binary composition root (HIST-20261211-01 unwired
//!    `QuarantinePrecheck` failure mode).
//! 3. A required production entrypoint in `boot-check.yaml` loses its production
//!    caller or a deferred policy entry becomes stale.

pub mod ast_scan;
mod graph;
pub mod policy;
mod visitor;

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use ast_scan::{
    is_registrar_booted, scan_production_rust, ProductionIndex, RegistrarDecl, RegistrarKind,
};
use forge_core::io_client::IoClient;
use policy::{
    discover_declared_consumers, discover_declared_destinations, load_reachability_policy,
    DeclaredConsumer, DeclaredDestination, DeferredConsumerPolicy, ReachabilityPolicy,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One static reachability violation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReachabilityFinding {
    pub code: String,
    pub subject: String,
    pub source: String,
    pub message: String,
}

/// Machine-readable report produced by `check_reachability`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReachabilityReport {
    pub files_scanned: usize,
    pub production_binaries: usize,
    pub reachable_files: usize,
    pub destinations_checked: usize,
    pub consumers_checked: usize,
    pub registrars_checked: usize,
    pub deferred_consumers: usize,
    pub deferred_registrars: usize,
    pub findings: Vec<ReachabilityFinding>,
}

impl ReachabilityReport {
    pub fn is_ok(&self) -> bool {
        self.findings.is_empty()
    }
}

fn is_dir<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsDir(path.to_path_buf()))? {
        RepoFsResponse::Bool(b) => Ok(b),
        _ => Err(RepoToolError::Io("unexpected IsDir response".into())),
    }
}

fn resolve_roots<F>(fs: &F, root: &Path) -> Result<(PathBuf, PathBuf), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let nested_rust = root.join("src/rust");
    if is_dir(fs, &nested_rust)? {
        return Ok((root.to_path_buf(), nested_rust));
    }
    if root.file_name().and_then(|n| n.to_str()) == Some("rust") {
        if let Some(repo) = root.parent().and_then(Path::parent) {
            if is_dir(fs, root)? {
                return Ok((repo.to_path_buf(), root.to_path_buf()));
            }
        }
    }
    Err(RepoToolError::Violation(format!(
        "vacuous scan: expected repository root containing src/rust under {}",
        root.display()
    )))
}

/// Run the Stage-1 reachability guard against `root` (either repo root or `src/rust`).
pub fn check_reachability<F>(fs: &F, root: &Path) -> Result<ReachabilityReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let (repo_root, rust_root) = resolve_roots(fs, root)?;
    let index = scan_production_rust(fs, &rust_root)?;
    if index.files_scanned == 0 {
        return Err(RepoToolError::Violation(format!(
            "vacuous scan: no production Rust source files under {}",
            rust_root.display()
        )));
    }

    let policy = load_reachability_policy(fs, &rust_root)?;
    let destinations = discover_declared_destinations(fs, &repo_root, &rust_root)?;
    let consumers = discover_declared_consumers(fs, &repo_root)?;

    let mut findings = Vec::new();
    let mut deferred_consumer_hits = 0usize;
    let mut deferred_registrar_hits = 0usize;

    check_destinations(&index, &destinations, &mut findings);
    check_consumers(
        &index,
        &consumers,
        &policy,
        &mut deferred_consumer_hits,
        &mut findings,
    );
    let registrars_checked =
        check_registrars(&index, &policy, &mut deferred_registrar_hits, &mut findings);
    check_required_entrypoints(&index, &policy, &mut findings);

    Ok(ReachabilityReport {
        files_scanned: index.files_scanned,
        production_binaries: index.bin_files.len(),
        reachable_files: index.reachable_files.len(),
        destinations_checked: destinations.len(),
        consumers_checked: consumers.len(),
        registrars_checked,
        deferred_consumers: deferred_consumer_hits,
        deferred_registrars: deferred_registrar_hits,
        findings,
    })
}

fn check_destinations(
    index: &ProductionIndex,
    destinations: &[DeclaredDestination],
    findings: &mut Vec<ReachabilityFinding>,
) {
    for dest in destinations {
        if !is_destination_reachable(index, dest) {
            findings.push(ReachabilityFinding {
                code: "unreachable_dispatch_destination".into(),
                subject: dest.destination.clone(),
                source: dest.source.clone(),
                message: format!(
                    "dispatch destination `{}` declared in {} has no non-#[cfg(test)] handler or caller reachable from a production binary",
                    dest.destination, dest.source
                ),
            });
        }
    }
}

fn is_destination_reachable(index: &ProductionIndex, dest: &DeclaredDestination) -> bool {
    for path in &index.reachable_files {
        let Some(facts) = index.files.get(path) else {
            continue;
        };
        if facts.string_literals.contains(&dest.destination) {
            return true;
        }
        if let Some(contract_rel) = &dest.contract_rel {
            if facts.template_contracts.contains(contract_rel) {
                return true;
            }
        }
        // Check constants referenced by this reachable file whose value equals `dest.destination`.
        for ident in &facts.referenced_idents {
            if index
                .const_values
                .get(ident)
                .is_some_and(|vals| vals.contains(&dest.destination))
            {
                return true;
            }
        }
    }
    false
}

/// Resolve every `PullRequest` in reachable production files into stream -> consumer bindings.
struct ReachablePulls {
    /// Explicit `(stream, consumer)` pairs resolved from literals or constants.
    exact: BTreeSet<(String, String)>,
    /// Streams that have a reachable dynamic consumer puller (e.g. pool/role/agent from config).
    dynamic_streams: BTreeSet<String>,
    /// Reachable files per stream (for checking literal tier names / prefixes in the pulling file).
    stream_files: BTreeMap<String, Vec<String>>,
}

fn collect_reachable_pulls(index: &ProductionIndex) -> ReachablePulls {
    let mut exact = BTreeSet::new();
    let mut dynamic_streams = BTreeSet::new();
    let mut stream_files: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for path in &index.reachable_files {
        let Some(facts) = index.files.get(path) else {
            continue;
        };
        for pull in &facts.pull_sites {
            let streams = resolve_expr_strings(index, facts, &pull.stream_expr);
            let consumers = resolve_expr_strings(index, facts, &pull.consumer_expr);

            for stream in streams {
                stream_files
                    .entry(stream.clone())
                    .or_default()
                    .push(path.clone());
                if !consumers.is_empty() {
                    for c in &consumers {
                        exact.insert((stream.clone(), c.clone()));
                    }
                } else {
                    // Check if the pulling file declares explicit static consumer string literals
                    // (e.g. `forge-branch-guardian.rs` iterating `["main", "rc", "release"]`),
                    // otherwise mark the stream as having a dynamic config-driven consumer puller.
                    let looks_like_config_var = matches!(
                        stream.as_str(),
                        "FORGE_TASKS" | "FORGE_RELEASES" | "FORGE_WORKSPACES"
                    );
                    if looks_like_config_var {
                        dynamic_streams.insert(stream.clone());
                    }
                    // Also record any explicit literal consumer names present in the pulling file
                    // (like `"main"`, `"rc"`, `"release"` in `forge-branch-guardian.rs`).
                    for lit in &facts.string_literals {
                        if !lit.is_empty() && lit.len() <= 64 && !lit.contains(' ') {
                            exact.insert((stream.clone(), lit.clone()));
                        }
                    }
                }
            }
        }
    }

    ReachablePulls {
        exact,
        dynamic_streams,
        stream_files,
    }
}

fn resolve_expr_strings(
    index: &ProductionIndex,
    facts: &ast_scan::FileFacts,
    expr: &str,
) -> Vec<String> {
    if expr.starts_with("FORGE_")
        || expr.contains('-')
        || expr.contains('.')
        || expr.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            && facts.string_literals.contains(expr)
    {
        return vec![expr.to_string()];
    }
    if let Some(val) = facts.defined_consts.get(expr) {
        return vec![val.clone()];
    }
    if let Some(vals) = index.const_values.get(expr) {
        return vals.iter().cloned().collect();
    }
    Vec::new()
}

fn is_consumer_reachable(
    index: &ProductionIndex,
    pulls: &ReachablePulls,
    stream: &str,
    consumer: &str,
) -> bool {
    if pulls
        .exact
        .contains(&(stream.to_string(), consumer.to_string()))
    {
        return true;
    }
    // `pvc-ready-<agent>` is a distinct named consumer family on `FORGE_WORKSPACES`
    // that requires a reachable production file that actually pulls `FORGE_WORKSPACES`
    // AND references `workspace_pvc_ready_consumer` or `"pvc-ready-"` (stream-admin
    // `configure()` in `jetstream.rs` does not count as a consumer puller).
    if stream == "FORGE_WORKSPACES" && consumer.starts_with("pvc-ready-") {
        return pulls
            .stream_files
            .get("FORGE_WORKSPACES")
            .is_some_and(|files| {
                files.iter().any(|p| {
                    index.files.get(p).is_some_and(|f| {
                        f.referenced_idents.contains("workspace_pvc_ready_consumer")
                            || f.string_literals
                                .iter()
                                .any(|s| s == consumer || s.starts_with("pvc-ready-"))
                    })
                })
            });
    }
    if pulls.dynamic_streams.contains(stream) {
        return true;
    }
    // Check if any pulling file for this stream references a constant resolving to `consumer`.
    if let Some(files) = pulls.stream_files.get(stream) {
        for p in files {
            if let Some(f) = index.files.get(p) {
                for ident in &f.referenced_idents {
                    if index
                        .const_values
                        .get(ident)
                        .is_some_and(|vals| vals.contains(consumer))
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn deferred_consumer_matches(
    policy: &DeferredConsumerPolicy,
    stream: &str,
    consumer: &str,
) -> bool {
    if policy.stream != stream {
        return false;
    }
    if let Some(prefix) = policy.consumer.strip_suffix('*') {
        consumer.starts_with(prefix)
    } else {
        policy.consumer == consumer
    }
}

fn check_consumers(
    index: &ProductionIndex,
    consumers: &[DeclaredConsumer],
    policy: &ReachabilityPolicy,
    deferred_hits: &mut usize,
    findings: &mut Vec<ReachabilityFinding>,
) {
    let pulls = collect_reachable_pulls(index);
    let mut used_deferred = BTreeSet::new();

    for c in consumers {
        if is_consumer_reachable(index, &pulls, &c.stream, &c.consumer) {
            continue;
        }
        if let Some((idx, _)) = policy
            .deferred_consumers
            .iter()
            .enumerate()
            .find(|(_, d)| deferred_consumer_matches(d, &c.stream, &c.consumer))
        {
            used_deferred.insert(idx);
            *deferred_hits += 1;
            continue;
        }
        findings.push(ReachabilityFinding {
            code: "unreachable_jetstream_consumer".into(),
            subject: c.key(),
            source: c.source.clone(),
            message: format!(
                "JetStream consumer `{}` declared in {} has no non-#[cfg(test)] consumer puller reachable from a production binary",
                c.key(),
                c.source
            ),
        });
    }

    for (idx, d) in policy.deferred_consumers.iter().enumerate() {
        if !used_deferred.contains(&idx) {
            findings.push(ReachabilityFinding {
                code: "stale_deferred_consumer".into(),
                subject: format!("{}/{}", d.stream, d.consumer),
                source: "boot-check.yaml".into(),
                message: format!(
                    "deferred_consumers entry `{}/{}` (owner {}) is stale (already wired or no longer declared)",
                    d.stream, d.consumer, d.owner_slice
                ),
            });
        }
    }
}

fn check_registrars(
    index: &ProductionIndex,
    policy: &ReachabilityPolicy,
    deferred_hits: &mut usize,
    findings: &mut Vec<ReachabilityFinding>,
) -> usize {
    let mut all_registrars: Vec<RegistrarDecl> = Vec::new();
    for facts in index.files.values() {
        all_registrars.extend(facts.registrars.iter().cloned());
    }
    all_registrars.sort();
    all_registrars.dedup();

    let deferred_map: BTreeMap<&str, &policy::DeferredRegistrarPolicy> = policy
        .deferred_registrars
        .iter()
        .map(|d| (d.registrar.as_str(), d))
        .collect();
    let mut used_deferred = BTreeSet::new();

    // Track concrete `(file, group_id)` pairs that already have at least one booted
    // production registrar (e.g. `register` is booted, so its sibling `register_with`
    // DI-injection overload for the exact same group_id in the same file is part of
    // a booted group).
    let mut booted_file_groups: BTreeSet<(String, String)> = BTreeSet::new();
    for decl in &all_registrars {
        if decl.kind == RegistrarKind::PreparedGroup && is_registrar_booted(index, decl) {
            if let Some(gid) = &decl.group_id {
                booted_file_groups.insert((decl.file.clone(), gid.clone()));
            }
        }
    }

    for decl in &all_registrars {
        let key = decl.key();
        if is_registrar_booted(index, decl) {
            continue;
        }
        if decl.kind == RegistrarKind::PreparedGroup
            && matches!(
                decl.fn_name.as_str(),
                "register_with" | "register_with_facade" | "register_with_requires"
            )
            && decl
                .group_id
                .as_ref()
                .is_some_and(|gid| booted_file_groups.contains(&(decl.file.clone(), gid.clone())))
        {
            continue;
        }
        if deferred_map.contains_key(key.as_str()) {
            used_deferred.insert(key);
            *deferred_hits += 1;
            continue;
        }
        let code = match decl.kind {
            RegistrarKind::PreparedGroup => "unwired_prepared_group_registrar",
            RegistrarKind::Bridge => "unwired_bridge_registrar",
        };
        let group_note = decl
            .group_id
            .as_deref()
            .map(|id| format!(" (group `{id}`)"))
            .unwrap_or_default();
        findings.push(ReachabilityFinding {
            code: code.into(),
            subject: key.clone(),
            source: decl.file.clone(),
            message: format!(
                "production {:?} registrar `{}`{} is never booted from any production binary composition root",
                decl.kind, key, group_note
            ),
        });
    }

    for d in &policy.deferred_registrars {
        if !used_deferred.contains(&d.registrar) {
            findings.push(ReachabilityFinding {
                code: "stale_deferred_registrar".into(),
                subject: d.registrar.clone(),
                source: "boot-check.yaml".into(),
                message: format!(
                    "deferred_registrars entry `{}` (owner {}) is stale (now wired or removed)",
                    d.registrar, d.owner_slice
                ),
            });
        }
    }

    all_registrars.len()
}

fn check_required_entrypoints(
    index: &ProductionIndex,
    policy: &ReachabilityPolicy,
    findings: &mut Vec<ReachabilityFinding>,
) {
    let pulls = collect_reachable_pulls(index);
    for req in &policy.required_production_entrypoints {
        let ok = match req.kind.as_str() {
            "registrar" => index.files.values().any(|f| {
                f.registrars
                    .iter()
                    .any(|r| r.key() == req.name && is_registrar_booted(index, r))
            }),
            "destination" => {
                let d = DeclaredDestination {
                    destination: req.name.clone(),
                    source: "boot-check.yaml".into(),
                    contract_rel: None,
                };
                is_destination_reachable(index, &d)
            }
            "consumer" => req
                .name
                .split_once('/')
                .is_some_and(|(s, c)| is_consumer_reachable(index, &pulls, s, c)),
            "symbol" => index.reachable_files.iter().any(|p| {
                index
                    .files
                    .get(p)
                    .is_some_and(|f| f.referenced_idents.contains(&req.name))
            }),
            _ => false,
        };
        if !ok {
            findings.push(ReachabilityFinding {
                code: "missing_required_production_entrypoint".into(),
                subject: format!("{}:{}", req.kind, req.name),
                source: "boot-check.yaml".into(),
                message: format!(
                    "required production entrypoint `{}` ({}) is not reachable from a production binary (expected via {})",
                    req.name, req.kind, req.caller_hint
                ),
            });
        }
    }
}
