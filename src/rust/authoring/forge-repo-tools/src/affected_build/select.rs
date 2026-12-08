use super::schema::validate_graph_schema;
use super::GLOBAL_INVALIDATION_FILES;
use crate::error::RepoToolError;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

const PORTAL_UI_TRIGGER_MODULES: &[&str] = &[
    "portal:ui-assets",
    "portal:design-docs",
    "crate:forge-ui",
    "crate:forge-ui-web",
    "crate:forge-web-host",
    "crate:forge-portal-web",
    "crate:forge-studio",
    "crate:forge-playtest-web",
    "crate:forge-game-engine",
    "crate:forge-game-scout",
    "crate:forge-ide",
    "crate:forge-agent",
    "crate:forge-remote",
    "crate:forge-remote-https",
];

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
        for input in m["embedded_repository_inputs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            exact
                .entry(input.to_string())
                .or_default()
                .insert(mid.to_string());
        }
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
        if GLOBAL_INVALIDATION_FILES.contains(&rel.as_str())
            || graph["global_files"].get(rel).is_some()
            || baseline_graph.is_some_and(|g| g["global_files"].get(rel).is_some())
        {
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
    if !matches!(scope, "all" | "portal") {
        return Err(RepoToolError::Config(format!(
            "SCOPE must be 'all' or 'portal', got {scope:?}"
        )));
    }
    select(
        graph,
        changed_files,
        baseline_graph,
        mode,
        scope,
        include_dev,
        repo_root,
    )
}

/// Select every reverse dependent on main and expand explicit foundation changes.
pub fn select_main_affected(
    graph: &Value,
    changed_files: &[String],
    baseline_graph: Option<&Value>,
    repo_root: &Path,
) -> Result<Value, RepoToolError> {
    select(
        graph,
        changed_files,
        baseline_graph,
        "build",
        "main",
        true,
        repo_root,
    )
}

fn select(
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
    let main = scope == "main";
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

    let (raw_changed, global_files, mut unmapped_files) =
        map_files_to_modules(graph, changed_files, baseline_graph);
    let mut changed_all: BTreeSet<String> = raw_changed.into_iter().collect();
    let mut embedded_inputs: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    if main {
        let paths: BTreeSet<&str> = changed_files.iter().map(String::as_str).collect();
        for graph in [Some(graph), baseline_graph].into_iter().flatten() {
            for module in graph["modules"].as_array().into_iter().flatten() {
                if let Some(id) = module["id"].as_str() {
                    for path in module["embedded_repository_inputs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        if paths.contains(path) {
                            embedded_inputs.entry(path).or_default().insert(id);
                            changed_all.insert(id.to_owned());
                        }
                    }
                }
            }
        }
    }
    let mut main_verification_inputs = Vec::new();
    if main {
        unmapped_files.retain(|path| {
            if main_verification_input(path) {
                main_verification_inputs.push(path.clone());
                return false;
            }
            !embedded_inputs.contains_key(path.as_str())
                && !(matches!(
                    path.as_str(),
                    "README.md" | "src/resources/deploy/k8s/README.md"
                ) || (path.starts_with("docs/") && path.ends_with(".md")))
        });
    }
    let root_changes: Vec<&str> = ["crate:forge-core", "crate:forge-foundation"]
        .into_iter()
        .filter(|id| main && changed_all.contains(*id))
        .collect();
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

    let selected: Vec<String> = if !root_changes.is_empty() {
        by_id_cur.keys().cloned().collect()
    } else if main {
        visited
            .iter()
            .filter(|id| by_id_cur.contains_key(*id))
            .cloned()
            .collect()
    } else {
        scoped_changed
            .iter()
            .chain(&scoped_direct)
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };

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
    let wasm_targets: Vec<_> = crate::ast_graph::PORTAL_WASM_TARGETS
        .iter()
        .copied()
        .filter(|(package, _)| rust_crates.iter().any(|c| c.as_str() == *package))
        .collect();

    let manifests = rust_crates
        .iter()
        .filter_map(|name| {
            by_id_cur[&format!("crate:{name}")]["workspace_manifest"]
                .as_str()
                .map(|m| (name.as_str(), m))
        })
        .collect();
    let commands = build_execution_commands(
        repo_root,
        &manifests,
        mode,
        &rust_crates,
        &python_modules,
        build_ui_assets,
        &wasm_targets,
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

    let mut plan = json!({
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
        "skipped_transitive": if main { Vec::new() } else { transitive_skipped.clone() },
        "filtered_out_of_scope": filtered_out_of_scope,
        "portal_ui_affected": portal_ui_affected,
        "selected_rust_crates": rust_crates,
        "selected_python_modules": python_modules,
        "build_ui_assets": build_ui_assets,
        "build_wasm_web": !wasm_targets.is_empty(),
        "cargo_note": if main {
            "Main selects changed crates and transitive reverse dependencies, or the full workspace for a declared root crate change."
        } else {
            "Cargo -p builds only changed + 1-hop direct-dependent crates (skipping downstream transitive dependents); Cargo may still compile required upstream prerequisites for dependency correctness. Run `make ci` for authoritative full-graph verification."
        },
        "commands": commands,
    });
    if main {
        plan["embedded_inputs"] = json!(embedded_inputs);
        plan["transitive_dependents"] = json!(transitive_skipped);
        plan["root_crate_changes"] = json!(root_changes);
        plan["main_verification_inputs"] = json!(main_verification_inputs);
        if let Some(argv) = plan["commands"]
            .as_array_mut()
            .and_then(|steps| steps.iter_mut().find(|step| step["kind"] == "cargo"))
            .and_then(|step| step["argv"].as_array_mut())
        {
            argv.push(json!("--all-features"));
        }
    }
    Ok(plan)
}

fn main_verification_input(path: &str) -> bool {
    let extension = Path::new(path).extension().and_then(|value| value.to_str());
    match extension {
        Some("sql") => path.starts_with("src/resources/deploy/mission-control/sql/"),
        Some("yaml" | "yml") => {
            path.starts_with("src/resources/deploy/k8s/") || path.starts_with(".github/workflows/")
        }
        Some("tpl") => path.starts_with("src/resources/deploy/k8s/charts/"),
        _ => false,
    }
}

fn build_execution_commands(
    repo_root: &Path,
    manifests: &BTreeMap<&str, &str>,
    mode: &str,
    rust_crates: &[String],
    python_modules: &[String],
    build_ui_assets: bool,
    wasm_targets: &[(&str, Option<&str>)],
) -> Vec<Value> {
    if mode == "check-portal-ui" {
        return Vec::new();
    }
    let manifest_for = |package: &str| {
        repo_root
            .join(
                manifests
                    .get(package)
                    .copied()
                    .unwrap_or("src/rust/Cargo.toml"),
            )
            .to_string_lossy()
            .into_owned()
    };
    let mut groups = BTreeMap::<String, Vec<&String>>::new();
    for package in rust_crates {
        groups
            .entry(manifest_for(package))
            .or_default()
            .push(package);
    }
    let mut commands = Vec::new();
    for (manifest, group) in groups {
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
        for c in group {
            argv.push("-p".into());
            argv.push(c.clone());
        }
        commands.push(json!({ "kind": "cargo", "argv": argv }));
    }

    for &(package, feature) in wasm_targets
        .iter()
        .filter(|_| mode == "build" || mode == "check")
    {
        let mut argv: Vec<String> = vec![
            "cargo".into(),
            mode.to_string(),
            "--manifest-path".into(),
            manifest_for(package),
            "--offline".into(),
            "--locked".into(),
            "-p".into(),
            package.into(),
            "--lib".into(),
            "--no-default-features".into(),
            "--target".into(),
            "wasm32-unknown-unknown".into(),
        ];
        if let Some(feature) = feature {
            argv.extend(["--features".into(), feature.into()]);
        }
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
