//! Strictly 1-hop direct-dependent selective build/check/test planner and executor
//! (port of `affected_build.py` + `pr-fast-gate` plan verification).

use crate::ast_graph::{default_ast_output_path, write_ast_graph};
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::yaml_io::{dump_yaml, load_yaml_strict};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

pub const GLOBAL_INVALIDATION_FILES: &[&str] = &[
    "Makefile",
    "src/rust/Cargo.toml",
    "src/rust/Cargo.lock",
    "src/rust/rustfmt.toml",
];

const VALID_MODULE_KINDS: &[&str] = &[
    "rust_crate",
    "rust_module",
    "python_module",
    "ui_asset_group",
];

const VALID_EDGE_KINDS: &[&str] = &["normal", "dev", "build", "mod", "import", "asset"];

const PORTAL_UI_TRIGGER_MODULES: &[&str] = &[
    "portal:ui-assets",
    "portal:design-docs",
    "crate:forge-ide-ui",
    "crate:forge-ide-web",
    "crate:forge-ide-web-host",
    "crate:forge-game-runtime",
    "crate:forge-ide",
    "crate:forge-agent",
    "crate:forge-remote",
    "crate:forge-remote-https",
];

/// Default output location for `affected-plan.yaml` (honors `CARGO_TARGET_DIR`).
pub fn default_plan_output_path(repo_root: &Path) -> PathBuf {
    let target_dir = std::env::var("CARGO_TARGET_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root.join("src/rust/target"));
    target_dir.join("ast").join("affected-plan.yaml")
}

/// Strictly validate canonical `ast-graph.yaml` (`format_version: 1`) schema.
pub fn validate_graph_schema(graph: &Value, label: &str) -> Result<(), RepoToolError> {
    let obj = graph
        .as_object()
        .ok_or_else(|| RepoToolError::Config(format!("{label}: expected a YAML mapping")))?;
    let fmt_ver = obj.get("format_version");
    if fmt_ver.and_then(Value::as_i64) != Some(1) {
        return Err(RepoToolError::Config(format!(
            "{label}: unsupported or missing format_version {fmt_ver:?} (expected 1)"
        )));
    }
    if !obj.get("complete").is_some_and(Value::is_boolean) {
        return Err(RepoToolError::Config(format!(
            "{label}: 'complete' must be a boolean"
        )));
    }
    let modules = obj
        .get("modules")
        .and_then(Value::as_array)
        .ok_or_else(|| RepoToolError::Config(format!("{label}: 'modules' must be a list")))?;

    let mut seen_ids = BTreeSet::new();
    for (idx, m) in modules.iter().enumerate() {
        let mobj = m.as_object().ok_or_else(|| {
            RepoToolError::Config(format!("{label}: modules[{idx}] must be a mapping"))
        })?;
        let mid = mobj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                RepoToolError::Config(format!(
                    "{label}: modules[{idx}].id must be a non-empty string"
                ))
            })?;
        if !seen_ids.insert(mid.to_string()) {
            return Err(RepoToolError::Config(format!(
                "{label}: duplicate module id {mid:?}"
            )));
        }
        let kind = mobj.get("kind").and_then(Value::as_str).unwrap_or("");
        if !VALID_MODULE_KINDS.contains(&kind) {
            return Err(RepoToolError::Config(format!(
                "{label}: modules[{idx}] ({mid}) has invalid kind {kind:?}"
            )));
        }
        if !mobj.get("path").is_some_and(Value::is_string) {
            return Err(RepoToolError::Config(format!(
                "{label}: modules[{idx}] ({mid}).path must be a string"
            )));
        }
        if let Some(pm) = mobj.get("portal_member") {
            if !pm.is_boolean() {
                return Err(RepoToolError::Config(format!(
                    "{label}: modules[{idx}] ({mid}).portal_member must be a boolean"
                )));
            }
        }
        let files = mobj.get("files").and_then(Value::as_array).ok_or_else(|| {
            RepoToolError::Config(format!(
                "{label}: modules[{idx}] ({mid}).files must be a list"
            ))
        })?;
        for (fidx, fentry) in files.iter().enumerate() {
            let fobj = fentry.as_object().ok_or_else(|| {
                RepoToolError::Config(format!(
                    "{label}: modules[{idx}].files[{fidx}] must be a mapping"
                ))
            })?;
            let ok = fobj
                .get("path")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if !ok {
                return Err(RepoToolError::Config(format!(
                    "{label}: modules[{idx}].files[{fidx}].path must be a non-empty string"
                )));
            }
        }
    }

    let edges = obj
        .get("edges")
        .and_then(Value::as_array)
        .ok_or_else(|| RepoToolError::Config(format!("{label}: 'edges' must be a list")))?;
    for (idx, edge) in edges.iter().enumerate() {
        let eobj = edge.as_object().ok_or_else(|| {
            RepoToolError::Config(format!("{label}: edges[{idx}] must be a mapping"))
        })?;
        for endpoint in ["from", "to"] {
            let val = eobj
                .get(endpoint)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RepoToolError::Config(format!(
                        "{label}: edges[{idx}].{endpoint} must be a non-empty string"
                    ))
                })?;
            if !seen_ids.contains(val) {
                return Err(RepoToolError::Config(format!(
                    "{label}: edges[{idx}].{endpoint} references unknown module {val:?}"
                )));
            }
        }
        let kind = eobj.get("kind").and_then(Value::as_str).unwrap_or("");
        if !VALID_EDGE_KINDS.contains(&kind) {
            return Err(RepoToolError::Config(format!(
                "{label}: edges[{idx}].kind invalid: {kind:?}"
            )));
        }
    }

    if let Some(gf) = obj.get("global_files") {
        let gf_obj = gf.as_object().ok_or_else(|| {
            RepoToolError::Config(format!(
                "{label}: 'global_files' must be a string->string mapping"
            ))
        })?;
        if !gf_obj.values().all(Value::is_string) {
            return Err(RepoToolError::Config(format!(
                "{label}: 'global_files' must be a string->string mapping"
            )));
        }
    }
    Ok(())
}

fn decode_utf8(raw: &[u8], label: &str) -> Result<String, RepoToolError> {
    std::str::from_utf8(raw)
        .map(String::from)
        .map_err(|_| RepoToolError::Config(format!("{label} returned non-UTF-8 path: {raw:?}")))
}

/// Detect NUL-safe `(changed_files, deleted_files)` relative to `repo_root`.
pub fn detect_git_changes<P>(
    proc: &P,
    repo_root: &Path,
    base_ref: &str,
) -> Result<(Vec<String>, Vec<String>), RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut changed = BTreeSet::new();
    let mut deleted = BTreeSet::new();
    let is_range = base_ref.contains("..");

    let mut diff_req = RepoProcRequest::captured(
        "git",
        vec![
            "diff".into(),
            "--name-status".into(),
            "--no-renames".into(),
            "-z".into(),
            base_ref.to_string(),
        ],
    );
    diff_req.cwd = Some(repo_root.to_path_buf());
    let resp = proc.execute(diff_req)?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git diff failed (exit {}): {}",
            resp.exit_code,
            resp.stderr_str().trim()
        )));
    }

    let tokens: Vec<&[u8]> = resp.stdout.split(|&b| b == 0).collect();
    let mut i = 0usize;
    while i < tokens.len() {
        let status_raw = tokens[i];
        if status_raw.is_empty() {
            i += 1;
            continue;
        }
        let status = decode_utf8(status_raw, "git diff status")?;
        if status.starts_with('R') || status.starts_with('C') {
            if i + 2 >= tokens.len() {
                return Err(RepoToolError::Parse(
                    "malformed git diff -z rename/copy record".into(),
                ));
            }
            let old_p = decode_utf8(tokens[i + 1], "git diff old path")?;
            let new_p = decode_utf8(tokens[i + 2], "git diff new path")?;
            if !old_p.is_empty() {
                changed.insert(old_p.clone());
                deleted.insert(old_p);
            }
            if !new_p.is_empty() {
                changed.insert(new_p);
            }
            i += 3;
            continue;
        }
        if i + 1 >= tokens.len() {
            return Err(RepoToolError::Parse("malformed git diff -z record".into()));
        }
        let path = decode_utf8(tokens[i + 1], "git diff path")?;
        if !path.is_empty() {
            changed.insert(path.clone());
            if status.starts_with('D') {
                deleted.insert(path);
            }
        }
        i += 2;
    }

    if !is_range {
        let mut untracked_req = RepoProcRequest::captured(
            "git",
            vec![
                "ls-files".into(),
                "--others".into(),
                "--exclude-standard".into(),
                "-z".into(),
            ],
        );
        untracked_req.cwd = Some(repo_root.to_path_buf());
        let uresp = proc.execute(untracked_req)?;
        if uresp.exit_code != 0 {
            return Err(RepoToolError::Process(format!(
                "git ls-files failed (exit {}): {}",
                uresp.exit_code,
                uresp.stderr_str().trim()
            )));
        }
        for entry in uresp.stdout.split(|&b| b == 0) {
            if entry.is_empty() {
                continue;
            }
            let path = decode_utf8(entry, "git ls-files")?;
            if !path.is_empty() {
                changed.insert(path);
            }
        }
    }

    Ok((changed.into_iter().collect(), deleted.into_iter().collect()))
}

fn file_hashes_from_graph(graph: &Value) -> BTreeMap<String, String> {
    let mut hashes = BTreeMap::new();
    for m in graph
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for f in m
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(p) = f.get("path").and_then(Value::as_str) {
                let sha = f.get("sha256").and_then(Value::as_str).unwrap_or("");
                hashes.insert(p.to_string(), sha.to_string());
            }
        }
    }
    hashes
}

/// Compare two `ast-graph.yaml` snapshots by file SHA-256, `global_files`, and crate `content_sha256`.
pub fn detect_ast_baseline_changed_files(
    baseline_graph: &Value,
    current_graph: &Value,
) -> Result<Vec<String>, RepoToolError> {
    validate_graph_schema(baseline_graph, "AST_BASELINE")?;
    validate_graph_schema(current_graph, "AST graph")?;

    let prev = file_hashes_from_graph(baseline_graph);
    let now = file_hashes_from_graph(current_graph);
    let mut changed = BTreeSet::new();
    for p in prev.keys().chain(now.keys()) {
        if prev.get(p) != now.get(p) {
            changed.insert(p.clone());
        }
    }

    let prev_g = baseline_graph
        .get("global_files")
        .and_then(Value::as_object);
    let now_g = current_graph.get("global_files").and_then(Value::as_object);
    let mut all_g: BTreeSet<&str> = BTreeSet::new();
    if let Some(m) = prev_g {
        all_g.extend(m.keys().map(String::as_str));
    }
    if let Some(m) = now_g {
        all_g.extend(m.keys().map(String::as_str));
    }
    for gp in all_g {
        if prev_g.and_then(|m| m.get(gp)) != now_g.and_then(|m| m.get(gp)) {
            changed.insert(gp.to_string());
        }
    }

    let prev_mods: BTreeMap<&str, &Value> = baseline_graph
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(|id| (id, m)))
        .collect();
    let now_mods: BTreeMap<&str, &Value> = current_graph
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(|id| (id, m)))
        .collect();
    let all_mids: BTreeSet<&str> = prev_mods.keys().chain(now_mods.keys()).copied().collect();
    for mid in all_mids {
        let pm = prev_mods.get(mid).copied();
        let nm = now_mods.get(mid).copied();
        if pm.and_then(|m| m.get("content_sha256")) != nm.and_then(|m| m.get("content_sha256")) {
            if let Some(m) = nm.or(pm) {
                if m.get("kind").and_then(Value::as_str) == Some("rust_crate") {
                    if let Some(mp) = m
                        .get("path")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        let prefix = format!("{mp}/");
                        if !changed.iter().any(|c| c.starts_with(&prefix)) {
                            changed.insert(format!("{mp}/Cargo.toml"));
                        }
                    }
                }
            }
        }
    }

    Ok(changed.into_iter().collect())
}

type OwnershipIndex = (BTreeMap<String, BTreeSet<String>>, Vec<(String, String)>);

fn build_ownership_index(graph: &Value) -> OwnershipIndex {
    let mut exact: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut dirs: Vec<(String, String)> = Vec::new();
    for m in graph
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mid) = m.get("id").and_then(Value::as_str) else {
            continue;
        };
        for f in m
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(fp) = f.get("path").and_then(Value::as_str) {
                exact
                    .entry(fp.to_string())
                    .or_default()
                    .insert(mid.to_string());
            }
        }
        let mpath = m
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_end_matches('/');
        if !mpath.is_empty() {
            if m.get("kind").and_then(Value::as_str) == Some("python_module") {
                exact
                    .entry(mpath.to_string())
                    .or_default()
                    .insert(mid.to_string());
            } else {
                dirs.push((mpath.to_string(), mid.to_string()));
            }
        }
    }
    dirs.sort_by_key(|b| std::cmp::Reverse(b.0.len()));
    (exact, dirs)
}

fn match_file_in_index(
    rel: &str,
    exact: &BTreeMap<String, BTreeSet<String>>,
    dirs: &[(String, String)],
) -> BTreeSet<String> {
    if let Some(owners) = exact.get(rel) {
        return owners.clone();
    }
    for (prefix, mid) in dirs {
        if rel == prefix || rel.starts_with(&format!("{prefix}/")) {
            let mut s = BTreeSet::new();
            s.insert(mid.clone());
            return s;
        }
    }
    BTreeSet::new()
}

/// Map repo-relative changed files into `(changed_modules, global_files, unmapped_files)`.
pub fn map_files_to_modules(
    graph: &Value,
    changed_files: &[String],
    baseline_graph: Option<&Value>,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (cur_exact, cur_dirs) = build_ownership_index(graph);
    let (base_exact, base_dirs) = baseline_graph
        .map(build_ownership_index)
        .unwrap_or_default();

    let mut changed_modules = BTreeSet::new();
    let mut global_files = BTreeSet::new();
    let mut unmapped = BTreeSet::new();

    for rel in changed_files {
        if GLOBAL_INVALIDATION_FILES.contains(&rel.as_str()) {
            global_files.insert(rel.clone());
            continue;
        }
        let mut matched = match_file_in_index(rel, &cur_exact, &cur_dirs);
        if baseline_graph.is_some() {
            matched.extend(match_file_in_index(rel, &base_exact, &base_dirs));
        }
        if matched.is_empty() {
            unmapped.insert(rel.clone());
        } else {
            changed_modules.extend(matched);
        }
    }

    (
        changed_modules.into_iter().collect(),
        global_files.into_iter().collect(),
        unmapped.into_iter().collect(),
    )
}

/// Configuration for `select_one_hop_affected` and `run_affected`.
#[derive(Clone, Debug)]
pub struct AffectedOptions {
    pub mode: String,
    pub scope: String,
    pub base_ref: String,
    pub include_dev: bool,
    pub dry_run: bool,
    pub allow_global: bool,
    pub refresh_ast: bool,
    pub ast_out: Option<PathBuf>,
    pub ast_baseline: Option<PathBuf>,
    pub plan_out: Option<PathBuf>,
    pub explicit_files: Vec<String>,
}

impl Default for AffectedOptions {
    fn default() -> Self {
        Self {
            mode: "build".into(),
            scope: "all".into(),
            base_ref: "HEAD".into(),
            include_dev: false,
            dry_run: false,
            allow_global: false,
            refresh_ast: true,
            ast_out: None,
            ast_baseline: None,
            plan_out: None,
            explicit_files: Vec::new(),
        }
    }
}

/// Compute strictly 1-hop direct-dependent selection, skipped transitive set, and execution commands.
pub fn select_one_hop_affected(
    graph: &Value,
    changed_files: &[String],
    baseline_graph: Option<&Value>,
    mode: &str,
    scope: &str,
    include_dev: bool,
    repo_root: &Path,
) -> Result<Value, RepoToolError> {
    validate_graph_schema(graph, "AST graph")?;
    if let Some(bg) = baseline_graph {
        validate_graph_schema(bg, "AST baseline graph")?;
    }
    if !matches!(mode, "build" | "check" | "test" | "check-portal-ui") {
        return Err(RepoToolError::Config(format!("unsupported mode: {mode:?}")));
    }
    if !matches!(scope, "all" | "portal") {
        return Err(RepoToolError::Config(format!(
            "SCOPE must be 'all' or 'portal', got {scope:?}"
        )));
    }

    let mut allowed_edge_kinds: BTreeSet<&str> =
        ["normal", "build", "asset", "import"].into_iter().collect();
    if include_dev || mode == "test" {
        allowed_edge_kinds.insert("dev");
    }

    let by_id_cur: BTreeMap<String, &Value> = graph
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            m.get("id")
                .and_then(Value::as_str)
                .map(|id| (id.to_string(), m))
        })
        .collect();
    let by_id_base: BTreeMap<String, &Value> = baseline_graph
        .and_then(|g| g.get("modules"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            m.get("id")
                .and_then(Value::as_str)
                .map(|id| (id.to_string(), m))
        })
        .collect();

    let mut all_known: BTreeSet<String> = by_id_cur.keys().cloned().collect();
    all_known.extend(by_id_base.keys().cloned());

    let mut rev_adj: BTreeMap<String, BTreeSet<String>> = all_known
        .iter()
        .map(|id| (id.clone(), BTreeSet::new()))
        .collect();
    for src_graph in [Some(graph), baseline_graph].into_iter().flatten() {
        for edge in src_graph
            .get("edges")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let kind = edge.get("kind").and_then(Value::as_str).unwrap_or("");
            if !allowed_edge_kinds.contains(kind) {
                continue;
            }
            let (Some(src), Some(dst)) = (
                edge.get("from").and_then(Value::as_str),
                edge.get("to").and_then(Value::as_str),
            ) else {
                continue;
            };
            if all_known.contains(src) && all_known.contains(dst) {
                rev_adj
                    .entry(dst.to_string())
                    .or_default()
                    .insert(src.to_string());
            }
        }
    }

    let (raw_changed, global_files, unmapped_files) =
        map_files_to_modules(graph, changed_files, baseline_graph);
    let changed_all: BTreeSet<String> = raw_changed.into_iter().collect();
    let changed_surviving: BTreeSet<String> = changed_all
        .iter()
        .filter(|id| by_id_cur.contains_key(*id))
        .cloned()
        .collect();
    let deleted_modules: Vec<String> = changed_all
        .iter()
        .filter(|id| !by_id_cur.contains_key(*id))
        .cloned()
        .collect();

    // Strictly 1-hop direct reverse dependents (non-transitive).
    let mut direct_set: BTreeSet<String> = BTreeSet::new();
    for mid in &changed_all {
        if let Some(deps) = rev_adj.get(mid) {
            for dep in deps {
                if by_id_cur.contains_key(dep) && !changed_surviving.contains(dep) {
                    direct_set.insert(dep.clone());
                }
            }
        }
    }

    // Full reverse reachability ONLY for transparent skipped_transitive and portal_ui_affected.
    let mut visited: BTreeSet<String> = changed_all.clone();
    let mut queue: VecDeque<String> = changed_all.iter().cloned().collect();
    while let Some(cur) = queue.pop_front() {
        if let Some(deps) = rev_adj.get(&cur) {
            for nxt in deps {
                if visited.insert(nxt.clone()) {
                    queue.push_back(nxt.clone());
                }
            }
        }
    }
    let transitive_skipped: Vec<String> = visited
        .iter()
        .filter(|id| {
            by_id_cur.contains_key(*id)
                && !changed_surviving.contains(*id)
                && !direct_set.contains(*id)
        })
        .cloned()
        .collect();

    let incomplete_graph = graph.get("complete").and_then(Value::as_bool) != Some(true)
        || baseline_graph
            .is_some_and(|bg| bg.get("complete").and_then(Value::as_bool) != Some(true));
    let mut invalidation_reasons: Vec<String> = Vec::new();
    if incomplete_graph {
        invalidation_reasons.push("incomplete_graph".into());
    }
    if !global_files.is_empty() {
        invalidation_reasons.push("global_invalidation".into());
    }
    if !unmapped_files.is_empty() {
        invalidation_reasons.push("unmapped_files".into());
    }
    let conservative_invalidation = !invalidation_reasons.is_empty();

    let is_portal = |mid: &str| {
        by_id_cur
            .get(mid)
            .and_then(|m| m.get("portal_member"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let (scoped_changed, scoped_direct, filtered_out_of_scope): (
        Vec<String>,
        Vec<String>,
        Vec<String>,
    ) = if scope == "portal" {
        let sc: Vec<String> = changed_surviving
            .iter()
            .filter(|m| is_portal(m))
            .cloned()
            .collect();
        let sd: Vec<String> = direct_set
            .iter()
            .filter(|m| is_portal(m))
            .cloned()
            .collect();
        let out: Vec<String> = changed_surviving
            .union(&direct_set)
            .filter(|m| !is_portal(m))
            .cloned()
            .collect();
        (sc, sd, out)
    } else {
        (
            changed_surviving.iter().cloned().collect(),
            direct_set.iter().cloned().collect(),
            Vec::new(),
        )
    };

    let selected: Vec<String> = scoped_changed
        .iter()
        .chain(scoped_direct.iter())
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let portal_ui_affected = conservative_invalidation
        || visited
            .iter()
            .any(|id| PORTAL_UI_TRIGGER_MODULES.contains(&id.as_str()));

    let rust_crates: Vec<String> = selected
        .iter()
        .filter_map(|mid| {
            let name = mid.strip_prefix("crate:")?;
            let is_crate = by_id_cur
                .get(mid)
                .and_then(|m| m.get("kind"))
                .and_then(Value::as_str)
                == Some("rust_crate");
            is_crate.then(|| name.to_string())
        })
        .collect();
    let python_modules: Vec<String> = selected
        .iter()
        .filter_map(|mid| {
            let m = by_id_cur.get(mid)?;
            if m.get("kind").and_then(Value::as_str) == Some("python_module") {
                m.get("path").and_then(Value::as_str).map(String::from)
            } else {
                None
            }
        })
        .collect();
    let build_ui_assets = selected.iter().any(|m| m == "portal:ui-assets");
    let build_wasm_web = rust_crates.iter().any(|c| c == "forge-ide-web");

    let commands = build_execution_commands(
        repo_root,
        mode,
        &rust_crates,
        &python_modules,
        build_ui_assets,
        build_wasm_web,
    );

    let mut graph_incomplete_reasons: BTreeSet<String> = BTreeSet::new();
    for g in [Some(graph), baseline_graph].into_iter().flatten() {
        for r in g
            .get("incomplete_reasons")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(s) = r.as_str() {
                graph_incomplete_reasons.insert(s.to_string());
            }
        }
    }

    let unique_changed: Vec<String> = changed_files
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    Ok(json!({
        "format_version": 1,
        "mode": mode,
        "scope": scope,
        "include_dev": include_dev || mode == "test",
        "allowed_edge_kinds": allowed_edge_kinds.into_iter().collect::<Vec<_>>(),
        "incomplete_graph": incomplete_graph,
        "graph_incomplete_reasons": graph_incomplete_reasons.into_iter().collect::<Vec<_>>(),
        "global_invalidation": !global_files.is_empty(),
        "unmapped_invalidation": !unmapped_files.is_empty(),
        "conservative_invalidation": conservative_invalidation,
        "invalidation_reasons": invalidation_reasons,
        "global_files": global_files,
        "changed_files": unique_changed,
        "unmapped_files": unmapped_files,
        "deleted_modules": deleted_modules,
        "changed_modules": scoped_changed,
        "direct_dependents": scoped_direct,
        "selected_modules": selected,
        "skipped_transitive": transitive_skipped,
        "filtered_out_of_scope": filtered_out_of_scope,
        "portal_ui_affected": portal_ui_affected,
        "selected_rust_crates": rust_crates,
        "selected_python_modules": python_modules,
        "build_ui_assets": build_ui_assets,
        "build_wasm_web": build_wasm_web,
        "cargo_note": "Cargo -p builds only changed + 1-hop direct-dependent crates (skipping downstream transitive dependents); Cargo may still compile required upstream prerequisites for dependency correctness. Run `make ci` for authoritative full-graph verification.",
        "commands": commands,
    }))
}

fn build_execution_commands(
    repo_root: &Path,
    mode: &str,
    rust_crates: &[String],
    python_modules: &[String],
    build_ui_assets: bool,
    build_wasm_web: bool,
) -> Vec<Value> {
    if mode == "check-portal-ui" {
        return Vec::new();
    }
    let manifest = repo_root
        .join("src/rust/Cargo.toml")
        .to_string_lossy()
        .into_owned();
    let mut commands = Vec::new();
    if !rust_crates.is_empty() {
        let mut argv: Vec<String> = vec![
            "cargo".into(),
            mode.to_string(),
            "--manifest-path".into(),
            manifest.clone(),
            "--offline".into(),
            "--locked".into(),
        ];
        if mode == "build" || mode == "check" {
            argv.push("--all-targets".into());
        }
        for c in rust_crates {
            argv.push("-p".into());
            argv.push(c.clone());
        }
        commands.push(json!({ "kind": "cargo", "argv": argv }));
    }

    if build_wasm_web && (mode == "build" || mode == "check") {
        let mut argv: Vec<String> = vec![
            "cargo".into(),
            mode.to_string(),
            "--manifest-path".into(),
            manifest.clone(),
            "--offline".into(),
            "--locked".into(),
            "-p".into(),
            "forge-ide-web".into(),
            "--lib".into(),
            "--no-default-features".into(),
            "--target".into(),
            "wasm32-unknown-unknown".into(),
        ];
        if mode == "build" {
            argv.push("--release".into());
        }
        commands.push(json!({ "kind": "cargo-wasm32", "argv": argv }));
    }

    if build_ui_assets {
        let ui_target = if mode == "test" {
            "ui-check"
        } else {
            "ui-build"
        };
        commands.push(json!({
            "kind": "ui-assets",
            "argv": ["make", ui_target],
        }));
    }

    if !python_modules.is_empty() && mode == "test" {
        for rel in python_modules {
            let p = Path::new(rel);
            if p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.starts_with("test_"))
            {
                let full = repo_root.join(rel);
                let cwd = full
                    .parent()
                    .unwrap_or(repo_root)
                    .to_string_lossy()
                    .into_owned();
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                commands.push(json!({
                    "kind": "python-test",
                    "cwd": cwd,
                    "argv": ["python3", "-B", "-m", "unittest", stem, "-v"],
                }));
            }
        }
    }

    commands
}

/// Outcome returned by `run_affected`.
#[derive(Clone, Debug)]
pub struct AffectedRunOutcome {
    pub exit_code: i32,
    pub plan_path: PathBuf,
    pub plan: Value,
    pub stdout_lines: Vec<String>,
    pub stderr_lines: Vec<String>,
}

/// Execute the full affected-build workflow through `IoClient` ports.
pub fn run_affected<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    opts: &AffectedOptions,
) -> Result<AffectedRunOutcome, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let ast_path = opts
        .ast_out
        .clone()
        .unwrap_or_else(|| default_ast_output_path(repo_root));
    let plan_path = opts
        .plan_out
        .clone()
        .unwrap_or_else(|| default_plan_output_path(repo_root));

    let exists = matches!(
        fs.execute(RepoFsRequest::IsFile(ast_path.clone()))?,
        RepoFsResponse::Bool(true)
    );
    if opts.refresh_ast || !exists {
        write_ast_graph(fs, proc, repo_root, Some(&ast_path))?;
    }
    let ast_bytes = match fs.execute(RepoFsRequest::ReadBytes(ast_path.clone()))? {
        RepoFsResponse::Bytes(b) => b,
        _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    };
    let graph = load_yaml_strict(&String::from_utf8_lossy(&ast_bytes))?;
    validate_graph_schema(&graph, &ast_path.to_string_lossy())?;

    let mut baseline_graph: Option<Value> = None;
    let changed_files = if !opts.explicit_files.is_empty() {
        opts.explicit_files
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    } else if let Some(bpath) = &opts.ast_baseline {
        let bbytes = match fs.execute(RepoFsRequest::ReadBytes(bpath.clone()))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        let bg = load_yaml_strict(&String::from_utf8_lossy(&bbytes))?;
        validate_graph_schema(&bg, &format!("AST_BASELINE ({})", bpath.display()))?;
        let cf = detect_ast_baseline_changed_files(&bg, &graph)?;
        baseline_graph = Some(bg);
        cf
    } else {
        let (cf, _deleted) = detect_git_changes(proc, repo_root, &opts.base_ref)?;
        cf
    };

    let plan = select_one_hop_affected(
        &graph,
        &changed_files,
        baseline_graph.as_ref(),
        &opts.mode,
        &opts.scope,
        opts.include_dev,
        repo_root,
    )?;

    let plan_yaml = dump_yaml(&plan)?;
    fs.execute(RepoFsRequest::WriteBytes {
        path: plan_path.clone(),
        bytes: plan_yaml.clone().into_bytes(),
    })?;

    let mut stdout_lines = Vec::new();
    let mut stderr_lines = Vec::new();

    if opts.mode == "check-portal-ui" {
        let affected = plan["portal_ui_affected"].as_bool().unwrap_or(true);
        stdout_lines.push(format!(
            "PORTAL_UI_AFFECTED={}",
            if affected { 1 } else { 0 }
        ));
        return Ok(AffectedRunOutcome {
            exit_code: 0,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    let changed_mods = str_list(&plan["changed_modules"]);
    let deleted_mods = str_list(&plan["deleted_modules"]);
    let direct_deps = str_list(&plan["direct_dependents"]);
    let skipped_trans = str_list(&plan["skipped_transitive"]);
    stdout_lines.push(format!(
        "affected-{}: scope={} changed={} deleted={} direct_1hop={} skipped_transitive={} plan={}",
        opts.mode,
        opts.scope,
        changed_mods.len(),
        deleted_mods.len(),
        direct_deps.len(),
        skipped_trans.len(),
        plan_path.display()
    ));
    if !changed_mods.is_empty() {
        stdout_lines.push(format!("  CHANGED: {}", changed_mods.join(", ")));
    }
    if !deleted_mods.is_empty() {
        stdout_lines.push(format!("  DELETED_MODULES: {}", deleted_mods.join(", ")));
    }
    if !direct_deps.is_empty() {
        stdout_lines.push(format!("  DIRECT_1HOP: {}", direct_deps.join(", ")));
    }
    if !skipped_trans.is_empty() {
        stdout_lines.push(format!(
            "  SKIPPED_TRANSITIVE: {}",
            skipped_trans.join(", ")
        ));
    }

    if plan["incomplete_graph"].as_bool().unwrap_or(false) {
        let reasons = str_list(&plan["graph_incomplete_reasons"]);
        let reason_str = if reasons.is_empty() {
            "complete=false".to_string()
        } else {
            reasons.join(", ")
        };
        stderr_lines.push(format!(
            "REFUSED: AST graph is incomplete ({reason_str}). Partial 1-hop selection cannot guarantee soundness; run `make ci`."
        ));
        if opts.dry_run {
            stdout_lines.push(plan_yaml);
        }
        return Ok(AffectedRunOutcome {
            exit_code: 3,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    if plan["unmapped_invalidation"].as_bool().unwrap_or(false) {
        let unmapped = str_list(&plan["unmapped_files"]);
        stderr_lines.push(format!(
            "REFUSED: Unmapped changed file(s) outside the AST dependency graph ({}). Never skipping unknown input; run `make ci` for authoritative verification.",
            unmapped.join(", ")
        ));
        if opts.dry_run {
            stdout_lines.push(plan_yaml);
        }
        return Ok(AffectedRunOutcome {
            exit_code: 3,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    let commands = plan["commands"].as_array().cloned().unwrap_or_default();
    if plan["global_invalidation"].as_bool().unwrap_or(false) {
        let globals = str_list(&plan["global_files"]);
        stderr_lines.push(format!(
            "WARNING: Global manifest/build file(s) changed ({}). A 1-hop partial rebuild cannot guarantee full-graph soundness; run `make ci` for authoritative verification.",
            globals.join(", ")
        ));
        if !opts.allow_global || commands.is_empty() {
            if opts.dry_run {
                stdout_lines.push(plan_yaml);
            }
            return Ok(AffectedRunOutcome {
                exit_code: 3,
                plan_path,
                plan,
                stdout_lines,
                stderr_lines,
            });
        }
    }

    if opts.dry_run {
        stdout_lines.push(plan_yaml);
        return Ok(AffectedRunOutcome {
            exit_code: 0,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    if commands.is_empty() {
        stdout_lines.push(format!(
            "affected-{}: no affected build/test targets — nothing to run.",
            opts.mode
        ));
        return Ok(AffectedRunOutcome {
            exit_code: 0,
            plan_path,
            plan,
            stdout_lines,
            stderr_lines,
        });
    }

    for step in &commands {
        let argv = str_list(&step["argv"]);
        if argv.is_empty() {
            continue;
        }
        let cwd = step
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| repo_root.to_path_buf());
        let mut req = RepoProcRequest::captured(&argv[0], argv[1..].to_vec());
        req.cwd = Some(cwd);
        req.inherit_stdio = true;
        let resp = proc.execute(req)?;
        if resp.exit_code != 0 {
            return Ok(AffectedRunOutcome {
                exit_code: if resp.exit_code > 0 {
                    resp.exit_code
                } else {
                    1
                },
                plan_path,
                plan,
                stdout_lines,
                stderr_lines,
            });
        }
    }

    Ok(AffectedRunOutcome {
        exit_code: 0,
        plan_path,
        plan,
        stdout_lines,
        stderr_lines,
    })
}

/// Inspect a written `affected-plan.yaml` after exit code 3 in CI (`pr-fast-gate`):
/// returns exit code `3` if `incomplete_graph` is true, or `0` if conservatively deferred.
pub fn check_affected_plan_deferral<F>(
    fs: &F,
    plan_path: &Path,
    mode: &str,
) -> Result<(i32, String), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let bytes = match fs.execute(RepoFsRequest::ReadBytes(plan_path.to_path_buf()))? {
        RepoFsResponse::Bytes(b) => b,
        _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    };
    let plan = load_yaml_strict(&String::from_utf8_lossy(&bytes))?;
    if plan.get("incomplete_graph").and_then(Value::as_bool) == Some(true) {
        let reasons = plan
            .get("graph_incomplete_reasons")
            .cloned()
            .unwrap_or(Value::Null);
        return Ok((
            3,
            format!("FAIL: {mode} refused due to incomplete AST graph: {reasons}"),
        ));
    }
    let reasons = plan
        .get("invalidation_reasons")
        .cloned()
        .unwrap_or(Value::Null);
    let globals = plan.get("global_files").cloned().unwrap_or(Value::Null);
    let unmapped = plan.get("unmapped_files").cloned().unwrap_or(Value::Null);
    Ok((
        0,
        format!(
            "NOTICE: {mode} conservatively deferred to authoritative full `check` job (reasons={reasons}, global={globals}, unmapped={unmapped})."
        ),
    ))
}

fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}
