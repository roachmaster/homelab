//! Layered dead-code detection for the Forge workspace and IDE portal
//! (port of `dead_code.py`).
//!
//! - Layer 1 (authoritative, hard-fail): `cargo clippy -- -A clippy::all -D dead_code
//!   -D unused_imports -D unused_variables -D unused_mut` across full or selective profiles.
//! - Layer 2 (advisory): Rust YAML AST reachability over `ast-graph.yaml` (unproven orphan
//!   `.rs` candidates, `#[allow(dead_code)]` census, unused `pub` items in internal portal crates).

use crate::affected_build::{detect_git_changes, select_one_hop_affected, validate_graph_schema};
use crate::ast_graph::{default_ast_output_path, write_ast_graph, PORTAL_RUST_CRATES};
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::yaml_io::{dump_yaml, load_yaml_strict};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};

forge_macros::render_template!(
    "authoring/forge-repo-tools/resources/dead_code_policy.yaml",
    "authoring/forge-repo-tools/templates/guard_tables.tmpl",
    "authoring/forge-repo-tools/resources/guard_tables.schema.yaml",
);

/// Default output location for `dead-code-report.yaml`.
pub fn default_report_path(repo_root: &Path) -> PathBuf {
    let target_dir = std::env::var("CARGO_TARGET_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root.join("src/rust/target"));
    target_dir.join("ast").join("dead-code-report.yaml")
}

/// Compiler profile spec for Layer 1 dead-code checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerProfile {
    pub name: String,
    pub command: Vec<String>,
}

/// Options controlling a `dead-code` run.
#[derive(Clone, Debug)]
pub struct DeadCodeOptions {
    pub scope: String,
    pub changed_only: bool,
    pub base_ref: String,
    pub refresh_ast: bool,
    pub ast_out: Option<PathBuf>,
    pub report_out: Option<PathBuf>,
}

impl Default for DeadCodeOptions {
    fn default() -> Self {
        Self {
            scope: "all".into(),
            changed_only: false,
            base_ref: "HEAD".into(),
            refresh_ast: true,
            ast_out: None,
            report_out: None,
        }
    }
}

/// Summary returned after executing `run_dead_code`.
#[derive(Clone, Debug)]
pub struct DeadCodeOutcome {
    pub passed: bool,
    pub report_path: PathBuf,
    pub report: Value,
    pub summary_line: String,
}

/// Build deterministic Layer 1 `cargo clippy` dead-code profiles (without mutating `RUSTFLAGS`).
pub fn build_compiler_profiles(
    manifest: &Path,
    scope: &str,
    changed_crates: Option<&[String]>,
) -> Result<Vec<CompilerProfile>, RepoToolError> {
    if !matches!(scope, "all" | "portal") {
        return Err(RepoToolError::Config(format!(
            "SCOPE must be 'all' or 'portal', got {scope:?}"
        )));
    }
    let manifest_s = manifest.to_string_lossy().into_owned();
    let mut profiles = Vec::new();

    if let Some(changed) = changed_crates {
        let mut selected: Vec<String> = changed
            .iter()
            .filter(|c| scope == "all" || PORTAL_RUST_CRATES.contains(&c.as_str()))
            .cloned()
            .collect();
        selected.sort();
        selected.dedup();
        if selected.is_empty() {
            return Ok(Vec::new());
        }
        let mut pkg_args: Vec<String> = Vec::new();
        for c in &selected {
            pkg_args.push("-p".into());
            pkg_args.push(c.clone());
        }
        let mut cmd_def = vec![
            "cargo".into(),
            "clippy".into(),
            "--manifest-path".into(),
            manifest_s.clone(),
            "--offline".into(),
            "--locked".into(),
            "--all-targets".into(),
        ];
        cmd_def.extend(pkg_args.clone());
        cmd_def.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
        profiles.push(CompilerProfile {
            name: "changed-default".into(),
            command: cmd_def,
        });

        let mut cmd_all = vec![
            "cargo".into(),
            "clippy".into(),
            "--manifest-path".into(),
            manifest_s.clone(),
            "--offline".into(),
            "--locked".into(),
            "--all-targets".into(),
            "--all-features".into(),
        ];
        cmd_all.extend(pkg_args);
        cmd_all.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
        profiles.push(CompilerProfile {
            name: "changed-all-features".into(),
            command: cmd_all,
        });

        if selected.iter().any(|c| c == "forge-ide-web") {
            let mut wasm = vec![
                "cargo".into(),
                "clippy".into(),
                "--manifest-path".into(),
                manifest_s,
                "--offline".into(),
                "--locked".into(),
                "-p".into(),
                "forge-ide-web".into(),
                "--lib".into(),
                "--no-default-features".into(),
                "--target".into(),
                "wasm32-unknown-unknown".into(),
            ];
            wasm.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
            profiles.push(CompilerProfile {
                name: "wasm32-forge-ide-web".into(),
                command: wasm,
            });
        }
        return Ok(profiles);
    }

    if scope == "portal" {
        let mut pkg_args = Vec::new();
        for &c in PORTAL_RUST_CRATES {
            pkg_args.push("-p".into());
            pkg_args.push(c.to_string());
        }
        let mut cmd_def = vec![
            "cargo".into(),
            "clippy".into(),
            "--manifest-path".into(),
            manifest_s.clone(),
            "--offline".into(),
            "--locked".into(),
            "--all-targets".into(),
        ];
        cmd_def.extend(pkg_args.clone());
        cmd_def.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
        profiles.push(CompilerProfile {
            name: "portal-default".into(),
            command: cmd_def,
        });

        let mut cmd_all = vec![
            "cargo".into(),
            "clippy".into(),
            "--manifest-path".into(),
            manifest_s.clone(),
            "--offline".into(),
            "--locked".into(),
            "--all-targets".into(),
            "--all-features".into(),
        ];
        cmd_all.extend(pkg_args);
        cmd_all.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
        profiles.push(CompilerProfile {
            name: "portal-all-features".into(),
            command: cmd_all,
        });
    } else {
        let mut cmd_def = vec![
            "cargo".into(),
            "clippy".into(),
            "--manifest-path".into(),
            manifest_s.clone(),
            "--offline".into(),
            "--locked".into(),
            "--workspace".into(),
            "--all-targets".into(),
        ];
        cmd_def.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
        profiles.push(CompilerProfile {
            name: "workspace-default".into(),
            command: cmd_def,
        });

        let mut cmd_all = vec![
            "cargo".into(),
            "clippy".into(),
            "--manifest-path".into(),
            manifest_s.clone(),
            "--offline".into(),
            "--locked".into(),
            "--workspace".into(),
            "--all-targets".into(),
            "--all-features".into(),
        ];
        cmd_all.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
        profiles.push(CompilerProfile {
            name: "workspace-all-features".into(),
            command: cmd_all,
        });
    }

    for &(crate_name, extra) in MINIMAL_NO_DEFAULT_PROFILES {
        if scope == "portal" && !PORTAL_RUST_CRATES.contains(&crate_name) {
            continue;
        }
        let suffix = if extra.is_empty() {
            String::new()
        } else {
            format!("-{}", extra.join("-").replace("--features-", ""))
        };
        let mut cmd = vec![
            "cargo".into(),
            "clippy".into(),
            "--manifest-path".into(),
            manifest_s.clone(),
            "--offline".into(),
            "--locked".into(),
            "--all-targets".into(),
            "-p".into(),
            crate_name.to_string(),
            "--no-default-features".into(),
        ];
        cmd.extend(extra.iter().map(|s| (*s).to_string()));
        cmd.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
        profiles.push(CompilerProfile {
            name: format!("no-default-{crate_name}{suffix}"),
            command: cmd,
        });
    }

    let mut wasm = vec![
        "cargo".into(),
        "clippy".into(),
        "--manifest-path".into(),
        manifest_s,
        "--offline".into(),
        "--locked".into(),
        "-p".into(),
        "forge-ide-web".into(),
        "--lib".into(),
        "--no-default-features".into(),
        "--target".into(),
        "wasm32-unknown-unknown".into(),
    ];
    wasm.extend(DEAD_CODE_CLIPPY_ARGS.iter().map(|s| (*s).to_string()));
    profiles.push(CompilerProfile {
        name: "wasm32-forge-ide-web".into(),
        command: wasm,
    });

    Ok(profiles)
}

fn run_compiler_layer<P>(
    proc: &P,
    manifest: &Path,
    scope: &str,
    changed_crates: Option<&[String]>,
) -> Result<Value, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let profiles = build_compiler_profiles(manifest, scope, changed_crates)?;
    let mut results = Vec::new();
    let mut passed = true;

    for profile in profiles {
        let resp = proc.execute(RepoProcRequest::captured(
            &profile.command[0],
            profile.command[1..].to_vec(),
        ))?;
        let ok = resp.exit_code == 0;
        if !ok {
            passed = false;
        }
        let diagnostics: Vec<String> = if ok {
            Vec::new()
        } else {
            resp.stderr_str()
                .lines()
                .filter(|l| !l.trim().is_empty())
                .take(80)
                .map(String::from)
                .collect()
        };
        results.push(json!({
            "profile": profile.name,
            "passed": ok,
            "exit_code": resp.exit_code,
            "diagnostics": diagnostics,
        }));
    }

    Ok(json!({
        "authoritative": true,
        "lint_args": DEAD_CODE_CLIPPY_ARGS[1..],
        "passed": passed,
        "profiles": results,
    }))
}

fn normalize_posix(path: &Path) -> String {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().replace('\\', "/")
}

fn resolve_mod_targets(
    declaring_file: &str,
    mlink: &Value,
    crate_files: &BTreeSet<String>,
    is_dir_root: bool,
) -> Vec<(String, bool)> {
    let decl_path = Path::new(declaring_file);
    let parent = decl_path.parent().unwrap_or_else(|| Path::new(""));
    let stem = decl_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let mod_name = mlink.get("name").and_then(Value::as_str).unwrap_or("");
    let path_override = mlink.get("path_override").and_then(Value::as_str);
    let cfg_path_overrides: Vec<&str> = mlink
        .get("attrs")
        .and_then(|a| a.get("cfg_path_overrides"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let inline_ancestors: Vec<&Value> = mlink
        .get("inline_ancestors")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().collect())
        .unwrap_or_default();

    let mut search_dirs: Vec<PathBuf> =
        if is_dir_root || matches!(stem, "lib" | "main" | "mod" | "build") {
            vec![parent.to_path_buf()]
        } else {
            vec![parent.join(stem)]
        };

    for anc in &inline_ancestors {
        let anc_name = anc.get("name").and_then(Value::as_str).unwrap_or("");
        let anc_override = anc.get("path_override").and_then(Value::as_str);
        let anc_cfg: Vec<&str> = anc
            .get("cfg_path_overrides")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut next_dirs = Vec::new();
        for d in &search_dirs {
            if let Some(ov) = anc_override {
                next_dirs.push(d.join(ov));
            }
            for cp in &anc_cfg {
                next_dirs.push(d.join(cp));
            }
            if (anc_override.is_none() || !anc_cfg.is_empty()) && !anc_name.is_empty() {
                next_dirs.push(d.join(anc_name));
            }
        }
        if !next_dirs.is_empty() {
            search_dirs = next_dirs;
        }
    }

    let mut candidates: Vec<(PathBuf, bool)> = Vec::new();
    for d in &search_dirs {
        if let Some(ov) = path_override {
            candidates.push((d.join(ov), true));
        }
        for cp in &cfg_path_overrides {
            candidates.push((d.join(cp), true));
        }
        if path_override.is_none() || !cfg_path_overrides.is_empty() {
            candidates.push((d.join(format!("{mod_name}.rs")), false));
            candidates.push((d.join(mod_name).join("mod.rs"), true));
        }
    }

    if (path_override.is_some() || !cfg_path_overrides.is_empty())
        && !is_dir_root
        && inline_ancestors.is_empty()
    {
        if let Some(ov) = path_override {
            candidates.push((parent.join(ov), true));
        }
        for cp in &cfg_path_overrides {
            candidates.push((parent.join(cp), true));
        }
    }

    let mut resolved = Vec::new();
    let mut seen = BTreeSet::new();
    for (cand, child_is_dir_root) in candidates {
        let norm = normalize_posix(&cand);
        if crate_files.contains(&norm) && seen.insert((norm.clone(), child_is_dir_root)) {
            resolved.push((norm, child_is_dir_root));
        }
    }
    resolved
}

fn walk_decls(
    decls: &[Value],
    crate_name: &str,
    file_path: &str,
    allow_dead_code_out: &mut Vec<Value>,
) {
    for decl in decls {
        if decl
            .get("attrs")
            .and_then(|a| a.get("allow_dead_code"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let line = decl
                .get("span")
                .and_then(|s| s.get("start"))
                .and_then(|s| s.get("line"))
                .and_then(Value::as_u64)
                .unwrap_or(1);
            allow_dead_code_out.push(json!({
                "crate": crate_name,
                "file": file_path,
                "kind": decl.get("kind").and_then(Value::as_str).unwrap_or("unknown"),
                "name": decl.get("name").and_then(Value::as_str).unwrap_or(""),
                "line": line,
                "disposition": "advisory",
            }));
        }
        if let Some(children) = decl.get("children").and_then(Value::as_array) {
            walk_decls(children, crate_name, file_path, allow_dead_code_out);
        }
    }
}

/// Layer 2: Rust workspace YAML AST reachability, advisory orphan candidates, and `pub` census.
pub fn analyze_rust_ast_layer(graph: &Value, scope: &str) -> Value {
    let mut advisory_orphan_candidates: Vec<Value> = Vec::new();
    let mut allow_dead_code_census: Vec<Value> = Vec::new();
    let mut advisory_unused_pub: Vec<Value> = Vec::new();

    let graph_complete = graph
        .get("complete")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut any_unparsed = false;
    let all_modules = graph
        .get("modules")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // Global per-file symbol reference index across all crates.
    let mut files_referencing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for m in &all_modules {
        if m.get("kind").and_then(Value::as_str) != Some("rust_crate") {
            continue;
        }
        for f in m
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let fpath = f.get("path").and_then(Value::as_str).unwrap_or("");
            let mut syms: BTreeSet<String> = f
                .get("file_references")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
            for imp in f
                .get("imports")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(p) = imp.get("path").and_then(Value::as_str) {
                    for part in p.split("::") {
                        if !part.is_empty() && part != "*" {
                            syms.insert(part.to_string());
                        }
                    }
                }
                if let Some(alias) = imp.get("alias").and_then(Value::as_str) {
                    syms.insert(alias.to_string());
                }
            }
            for sym in syms {
                files_referencing
                    .entry(sym)
                    .or_default()
                    .insert(fpath.to_string());
            }
        }
    }

    let rust_modules: Vec<&Value> = all_modules
        .iter()
        .filter(|m| {
            m.get("kind").and_then(Value::as_str) == Some("rust_crate")
                && (scope == "all"
                    || m.get("portal_member")
                        .and_then(Value::as_bool)
                        .unwrap_or(false))
        })
        .collect();

    for m in &rust_modules {
        let crate_name = m
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| s.strip_prefix("crate:"))
            .unwrap_or("");
        let mod_path = m.get("path").and_then(Value::as_str).unwrap_or("");
        let mut files_map: BTreeMap<String, &Value> = BTreeMap::new();
        for f in m
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(fp) = f.get("path").and_then(Value::as_str) {
                files_map.insert(fp.to_string(), f);
            }
        }
        let crate_files: BTreeSet<String> = files_map.keys().cloned().collect();

        let roots: BTreeSet<String> = m
            .get("target_src_paths")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|p| crate_files.contains(*p))
            .map(String::from)
            .collect();

        let mut visited_states: BTreeSet<(String, bool)> =
            roots.iter().map(|r| (r.clone(), true)).collect();
        let mut visited_files: BTreeSet<String> = roots;
        let mut queue: VecDeque<(String, bool)> = visited_states.iter().cloned().collect();

        let mut crate_has_item_macros = false;
        let mut crate_has_dynamic_include = false;
        let mut crate_has_unparsed = false;
        for fdata in files_map.values() {
            if fdata.get("status").and_then(Value::as_str) != Some("parsed") {
                crate_has_unparsed = true;
                any_unparsed = true;
            }
            if fdata
                .get("has_item_macros")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                crate_has_item_macros = true;
            }
            if fdata
                .get("has_dynamic_include")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                crate_has_dynamic_include = true;
            }
        }

        while let Some((cur, cur_is_dir_root)) = queue.pop_front() {
            let Some(fdata) = files_map.get(&cur) else {
                continue;
            };
            for mlink in fdata
                .get("modules")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if mlink
                    .get("inline")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    continue;
                }
                for (tgt, tgt_is_dir_root) in
                    resolve_mod_targets(&cur, mlink, &crate_files, cur_is_dir_root)
                {
                    visited_files.insert(tgt.clone());
                    let state = (tgt, tgt_is_dir_root);
                    if visited_states.insert(state.clone()) {
                        queue.push_back(state);
                    }
                }
            }
            for inc in fdata
                .get("includes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let parent = Path::new(&cur).parent().unwrap_or_else(|| Path::new(""));
                for base in [parent, Path::new(mod_path)] {
                    let norm = normalize_posix(&base.join(inc));
                    if crate_files.contains(&norm) {
                        visited_files.insert(norm.clone());
                        let state = (norm, cur_is_dir_root);
                        if visited_states.insert(state.clone()) {
                            queue.push_back(state);
                        }
                    }
                }
            }
        }

        let mut context_notes = vec!["static_ast_without_macro_expansion_or_cfg_eval"];
        if !graph_complete {
            context_notes.push("graph_incomplete");
        }
        if crate_has_unparsed {
            context_notes.push("crate_has_unparsed_files");
        }
        if crate_has_item_macros {
            context_notes.push("crate_has_item_macros");
        }
        if crate_has_dynamic_include {
            context_notes.push("crate_has_dynamic_include");
        }

        for orphan in crate_files.difference(&visited_files) {
            advisory_orphan_candidates.push(json!({
                "crate": crate_name,
                "file": orphan,
                "disposition": "advisory",
                "proof_status": "unproven",
                "context_notes": context_notes,
            }));
        }

        for (fpath, fdata) in &files_map {
            let decls = fdata
                .get("declarations")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            walk_decls(decls, crate_name, fpath, &mut allow_dead_code_census);

            if !INTERNAL_PORTAL_PUB_CRATES.contains(&crate_name)
                || fpath.contains("/tests/")
                || fpath.contains("/examples/")
                || fpath.ends_with("/build.rs")
            {
                continue;
            }
            for decl in decls {
                if decl.get("visibility").and_then(Value::as_str) != Some("pub") {
                    continue;
                }
                let kind = decl.get("kind").and_then(Value::as_str).unwrap_or("");
                if !matches!(
                    kind,
                    "function"
                        | "struct"
                        | "enum"
                        | "union"
                        | "trait"
                        | "type_alias"
                        | "constant"
                        | "static"
                ) {
                    continue;
                }
                let attrs = decl.get("attrs");
                if attrs
                    .and_then(|a| a.get("is_test"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || attrs
                        .and_then(|a| a.get("exported"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                {
                    continue;
                }
                let name = decl.get("name").and_then(Value::as_str).unwrap_or("");
                if name.is_empty() || name == "main" {
                    continue;
                }
                let has_other_ref = files_referencing
                    .get(name)
                    .is_some_and(|refs| refs.iter().any(|r| r != fpath));
                if !has_other_ref {
                    let line = decl
                        .get("span")
                        .and_then(|s| s.get("start"))
                        .and_then(|s| s.get("line"))
                        .and_then(Value::as_u64)
                        .unwrap_or(1);
                    advisory_unused_pub.push(json!({
                        "crate": crate_name,
                        "file": fpath,
                        "kind": kind,
                        "name": name,
                        "line": line,
                        "disposition": "advisory",
                    }));
                }
            }
        }
    }

    let layer_passed = graph_complete && !rust_modules.is_empty() && !any_unparsed;

    json!({
        "crates_analyzed": rust_modules.len(),
        "complete": graph_complete,
        "any_unparsed": any_unparsed,
        "advisory_orphan_candidates": advisory_orphan_candidates,
        "allow_dead_code_census": allow_dead_code_census,
        "advisory_unused_pub_candidates": advisory_unused_pub,
        "passed": layer_passed,
    })
}

/// Execute layered dead-code analysis (Layer 1 compiler + Layer 2 Rust YAML AST) and write report.
pub fn run_dead_code<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    opts: &DeadCodeOptions,
) -> Result<DeadCodeOutcome, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let ast_path = opts
        .ast_out
        .clone()
        .unwrap_or_else(|| default_ast_output_path(repo_root));
    let report_path = opts
        .report_out
        .clone()
        .unwrap_or_else(|| default_report_path(repo_root));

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

    let changed_crates: Option<Vec<String>> = if opts.changed_only {
        let (changed_files, _) = detect_git_changes(proc, repo_root, &opts.base_ref)?;
        let plan = select_one_hop_affected(
            &graph,
            &changed_files,
            None,
            "check",
            &opts.scope,
            false,
            repo_root,
        )?;
        let invalidation_requires_full = plan["incomplete_graph"].as_bool() == Some(true)
            || plan["global_invalidation"].as_bool() == Some(true)
            || plan["unmapped_invalidation"].as_bool() == Some(true);
        if invalidation_requires_full {
            None
        } else {
            let crates = plan["selected_rust_crates"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            Some(crates)
        }
    } else {
        None
    };

    let manifest = repo_root.join("src/rust/Cargo.toml");
    let layer1 = run_compiler_layer(proc, &manifest, &opts.scope, changed_crates.as_deref())?;
    let layer2 = analyze_rust_ast_layer(&graph, &opts.scope);

    let l1_pass = layer1["passed"].as_bool().unwrap_or(false);
    let l2_pass = layer2["passed"].as_bool().unwrap_or(false);
    let passed = l1_pass && l2_pass;

    let report = json!({
        "format_version": 1,
        "scope": opts.scope,
        "changed_only": opts.changed_only,
        "passed": passed,
        "layer1_rust_compiler": layer1,
        "layer2_rust_yaml_ast": layer2,
    });
    let yaml = dump_yaml(&report)?;
    fs.execute(RepoFsRequest::WriteBytes {
        path: report_path.clone(),
        bytes: yaml.into_bytes(),
    })?;

    let summary_line = format!(
        "dead-code summary: scope={} changed_only={} compiler_profiles={} ({}) advisory_ast_orphans={} allow_dead_code={} advisory_pub={} report={}",
        opts.scope,
        i32::from(opts.changed_only),
        report["layer1_rust_compiler"]["profiles"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
        if l1_pass { "PASS" } else { "FAIL" },
        report["layer2_rust_yaml_ast"]["advisory_orphan_candidates"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
        report["layer2_rust_yaml_ast"]["allow_dead_code_census"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
        report["layer2_rust_yaml_ast"]["advisory_unused_pub_candidates"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0),
        report_path.display()
    );

    Ok(DeadCodeOutcome {
        passed,
        report_path,
        report,
        summary_line,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemoryRepoFs, MemoryRepoProcess};

    #[test]
    fn layer2_fails_closed_on_incomplete_empty_or_unparsed_graph() {
        let incomplete = json!({
            "format_version": 1,
            "complete": false,
            "modules": [{
                "id": "crate:a",
                "kind": "rust_crate",
                "path": "src/rust/a",
                "portal_member": false,
                "target_src_paths": ["src/rust/a/src/lib.rs"],
                "files": [{
                    "path": "src/rust/a/src/lib.rs",
                    "status": "parsed",
                    "modules": [],
                    "includes": [],
                    "imports": [],
                    "file_references": [],
                    "declarations": []
                }]
            }]
        });
        assert_eq!(analyze_rust_ast_layer(&incomplete, "all")["passed"], false);

        let empty = json!({"format_version": 1, "complete": true, "modules": []});
        assert_eq!(analyze_rust_ast_layer(&empty, "all")["passed"], false);

        let unparsed = json!({
            "format_version": 1,
            "complete": true,
            "modules": [{
                "id": "crate:a",
                "kind": "rust_crate",
                "path": "src/rust/a",
                "portal_member": false,
                "target_src_paths": ["src/rust/a/src/lib.rs"],
                "files": [{
                    "path": "src/rust/a/src/lib.rs",
                    "status": "parse_error",
                    "modules": [],
                    "includes": [],
                    "imports": [],
                    "file_references": [],
                    "declarations": []
                }]
            }]
        });
        assert_eq!(analyze_rust_ast_layer(&unparsed, "all")["passed"], false);
    }

    #[test]
    fn changed_only_falls_back_to_full_compiler_profiles_on_global_invalidation() {
        let fs = MemoryRepoFs::new();
        let ast_yaml = dump_yaml(&json!({
            "format_version": 1,
            "workspace_root": ".",
            "complete": true,
            "incomplete_reasons": [],
            "global_files": {"Makefile": "111"},
            "modules": [{
                "id": "crate:forge-core",
                "kind": "rust_crate",
                "path": "src/rust/kernel/forge-core",
                "portal_member": false,
                "target_src_paths": ["src/rust/kernel/forge-core/src/lib.rs"],
                "files": [{
                    "path": "src/rust/kernel/forge-core/src/lib.rs",
                    "sha256": "aaa",
                    "status": "parsed",
                    "modules": [],
                    "includes": [],
                    "imports": [],
                    "file_references": [],
                    "declarations": []
                }]
            }],
            "edges": []
        }))
        .unwrap();
        let ast_path = PathBuf::from("/repo/out/ast-graph.yaml");
        let report_path = PathBuf::from("/repo/out/dead-code-report.yaml");
        fs.seed(&ast_path, ast_yaml.as_bytes());
        let proc = MemoryRepoProcess::ok(b"");
        proc.push_response(0, b"M\0Makefile\0", b"");
        let outcome = run_dead_code(
            &fs,
            &proc,
            Path::new("/repo"),
            &DeadCodeOptions {
                scope: "all".into(),
                changed_only: true,
                refresh_ast: false,
                base_ref: "origin/main...HEAD".into(),
                ast_out: Some(ast_path),
                report_out: Some(report_path),
            },
        )
        .unwrap();
        let profiles = outcome.report["layer1_rust_compiler"]["profiles"]
            .as_array()
            .unwrap();
        assert!(
            !profiles.is_empty(),
            "global invalidation must run full compiler profiles instead of 0 profiles: {}",
            outcome.report
        );
    }
}
