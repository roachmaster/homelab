//! Workspace YAML AST and direct-dependency graph generator (port of `ast_graph.py`).
//!
//! Merges:
//! 1. Expanded Rust AST from `forge-ide ast-graph --format json`
//! 2. Cargo workspace package/target/edge metadata (`cargo metadata --no-deps`)
//! 3. Any remaining Python script files under portal/script roots (retired in Phase 5)
//! 4. Explicit portal UI asset (`portal:ui-assets`) and design doc (`portal:design-docs`) edges
//!    plus global manifest/build file SHA-256 digests.

mod compiler_inputs;

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::yaml_io::dump_yaml;
use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const PORTAL_RUST_CRATES: &[&str] = &[
    "forge-ui",
    "forge-ui-web",
    "forge-web-host",
    "forge-portal-web",
    "forge-studio",
    "forge-game-engine",
    "forge-playtest-web",
    "forge-game-scout",
    "forge-ide",
    "forge-remote",
    "forge-remote-https",
    "forge-agent",
];

/// Browser artifacts built for the portal and the feature that enables their WASM boundary.
pub(crate) const PORTAL_WASM_TARGETS: &[(&str, Option<&str>)] = &[
    ("forge-portal-web", None),
    ("forge-game-scout", Some("playtest-wasm")),
];

pub const UI_ASSET_FILES: &[&str] = &[
    "src/rust/applications/forge-portal-web/ui/theme.yaml",
    "src/rust/ui/forge-ui-web/ui/styles.yaml",
    "src/rust/ui/forge-ui-web/ui/stylesheet.forge",
    "src/rust/ui/forge-ui-web/ui/document.forge",
];

pub const DESIGN_DOC_FILES: &[&str] = &[
    "docs/design/implementation-status.md",
    "docs/proposals/forge-game-engine.md",
    "docs/architecture/content-identity.md",
];

pub const GLOBAL_TRACKED_FILES: &[&str] = &[
    "Makefile",
    "rust-toolchain.toml",
    "src/rust/Cargo.toml",
    "src/rust/Cargo.lock",
    "src/rust/rustfmt.toml",
];

pub const PYTHON_SCAN_ROOTS: &[&str] = &[
    "src/resources/deploy/mission-control",
    "src/rust/scripts",
    "src/python",
];

/// Default output location for `ast-graph.yaml` (honors `CARGO_TARGET_DIR`).
pub fn default_ast_output_path(repo_root: &Path) -> PathBuf {
    let target_dir = std::env::var("CARGO_TARGET_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root.join("src/rust/target"));
    target_dir.join("ast").join("ast-graph.yaml")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn aggregate_sha256(entries: &[(String, String)]) -> String {
    let mut sorted = entries.to_vec();
    sorted.sort();
    let mut hasher = Sha256::new();
    for (path, digest) in sorted {
        hasher.update(format!("{path}:{digest}\n").as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn rust_module_path(crate_name: &str, crate_rel_file: &str) -> String {
    let stem = crate_name.replace('-', "_");
    let rel = crate_rel_file
        .strip_prefix("src/")
        .unwrap_or(crate_rel_file);
    if rel == "lib.rs" || rel == "main.rs" {
        return stem;
    }
    let trimmed = if let Some(s) = rel.strip_suffix("/mod.rs") {
        s
    } else if let Some(s) = rel.strip_suffix(".rs") {
        s
    } else {
        rel
    };
    let parts: Vec<&str> = trimmed.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        stem
    } else {
        let mut all = vec![stem.as_str()];
        all.extend(parts);
        all.join("::")
    }
}

fn py_module_id(rel_path: &str) -> String {
    if let Some(stem) = rel_path.strip_suffix(".py") {
        format!("py:{stem}")
    } else {
        format!("py:{rel_path}")
    }
}

fn is_file<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsFile(path.to_path_buf()))? {
        RepoFsResponse::Bool(v) => Ok(v),
        _ => Err(RepoToolError::Io("unexpected IsFile response".into())),
    }
}

fn read_bytes<F>(fs: &F, path: &Path) -> Result<Vec<u8>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ReadBytes(path.to_path_buf()))? {
        RepoFsResponse::Bytes(b) => Ok(b),
        _ => Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    }
}

/// Collect SHA-256 digests of global workspace files (`Makefile`, `Cargo.toml`, `Cargo.lock`, `rustfmt.toml`).
pub fn collect_global_file_digests<F>(
    fs: &F,
    repo_root: &Path,
) -> Result<BTreeMap<String, String>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let mut digests = BTreeMap::new();
    let mut tracked: Vec<&str> = GLOBAL_TRACKED_FILES.to_vec();
    tracked.sort_unstable();
    for rel in tracked {
        let full = repo_root.join(rel);
        if is_file(fs, &full)? {
            let bytes = read_bytes(fs, &full)?;
            digests.insert(rel.to_string(), sha256_hex(&bytes));
        }
    }
    Ok(digests)
}

/// Run `cargo metadata --offline --locked --no-deps --format-version 1` via `RepoProcClient`.
pub fn run_cargo_metadata<P>(proc: &P, manifest: &Path) -> Result<Value, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let resp = proc.execute(RepoProcRequest::captured(
        "cargo",
        vec![
            "metadata".into(),
            "--manifest-path".into(),
            manifest.to_string_lossy().into_owned(),
            "--offline".into(),
            "--locked".into(),
            "--no-deps".into(),
            "--format-version".into(),
            "1".into(),
        ],
    ))?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "cargo metadata failed (exit {}): {}",
            resp.exit_code,
            resp.stderr_str().trim()
        )));
    }
    serde_json::from_str(&resp.stdout_str())
        .map_err(|e| RepoToolError::Parse(format!("cargo metadata JSON: {e}")))
}

/// Run `forge-ide ast-graph --format json <scan_root>` via `RepoProcClient`.
pub fn run_forge_ide_ast_graph<P>(
    proc: &P,
    scan_root: &Path,
    manifest: &Path,
) -> Result<Value, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let resp = proc.execute(RepoProcRequest::captured(
        "cargo",
        vec![
            "run".into(),
            "--quiet".into(),
            "--manifest-path".into(),
            manifest.to_string_lossy().into_owned(),
            "--offline".into(),
            "--locked".into(),
            "--package".into(),
            "forge-ide".into(),
            "--no-default-features".into(),
            "--features".into(),
            "cli".into(),
            "--bin".into(),
            "forge-ide".into(),
            "--".into(),
            "ast-graph".into(),
            "--format".into(),
            "json".into(),
            scan_root.to_string_lossy().into_owned(),
        ],
    ))?;
    if resp.exit_code != 0 && resp.exit_code != 3 {
        return Err(RepoToolError::Process(format!(
            "forge-ide ast-graph failed (exit {}): {}",
            resp.exit_code,
            resp.stderr_str().trim()
        )));
    }
    let parsed: Value = serde_json::from_str(&resp.stdout_str())
        .map_err(|e| RepoToolError::Parse(format!("forge-ide ast-graph invalid JSON: {e}")))?;
    if !parsed.is_object() {
        return Err(RepoToolError::Parse(
            "forge-ide ast-graph emitted non-mapping JSON".into(),
        ));
    }
    Ok(parsed)
}

fn scan_remaining_python_modules<F>(
    fs: &F,
    repo_root: &Path,
) -> Result<(Vec<Value>, Vec<Value>), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let mut py_files: Vec<(String, Vec<u8>)> = Vec::new();
    for root_rel in PYTHON_SCAN_ROOTS {
        let dir = repo_root.join(root_rel);
        let is_dir = matches!(
            fs.execute(RepoFsRequest::IsDir(dir.clone()))?,
            RepoFsResponse::Bool(true)
        );
        if !is_dir {
            continue;
        }
        let paths = match fs.execute(RepoFsRequest::WalkFiles {
            root: dir,
            skip_dirs: vec![
                ".git".into(),
                "target".into(),
                "__pycache__".into(),
                "node_modules".into(),
                ".venv".into(),
            ],
        })? {
            RepoFsResponse::Paths(p) => p,
            _ => continue,
        };
        for p in paths {
            if p.extension().and_then(|e| e.to_str()) != Some("py") {
                continue;
            }
            if let Ok(rel) = p.strip_prefix(repo_root) {
                let rel_s = rel.to_string_lossy().replace('\\', "/");
                let bytes = read_bytes(fs, &p)?;
                py_files.push((rel_s, bytes));
            }
        }
    }
    py_files.sort_by(|a, b| a.0.cmp(&b.0));

    let by_rel: BTreeMap<String, String> = py_files
        .iter()
        .map(|(rel, _)| (rel.clone(), py_module_id(rel)))
        .collect();

    let mut modules = Vec::new();
    let mut edges_set: BTreeSet<(String, String)> = BTreeSet::new();

    for (rel, bytes) in &py_files {
        let digest = sha256_hex(bytes);
        let text = String::from_utf8_lossy(bytes);
        let src_id = py_module_id(rel);
        let src_dir = Path::new(rel).parent().unwrap_or_else(|| Path::new(""));
        let mut search_dirs = vec![src_dir.to_path_buf()];
        if src_dir.file_name().and_then(|s| s.to_str()) == Some("tests") {
            if let Some(p) = src_dir.parent() {
                search_dirs.push(p.to_path_buf());
            }
        }

        for line in text.lines() {
            let trimmed = line.trim();
            let candidate_mod = if let Some(rest) = trimmed.strip_prefix("import ") {
                rest.split_whitespace()
                    .next()
                    .map(|s| s.trim_end_matches(','))
            } else if let Some(rest) = trimmed.strip_prefix("from ") {
                rest.split_whitespace().next()
            } else {
                None
            };
            if let Some(mod_name) = candidate_mod {
                let mod_path = mod_name.trim_start_matches('.').replace('.', "/");
                if !mod_path.is_empty() {
                    for base in &search_dirs {
                        let cand = if base.as_os_str().is_empty() {
                            format!("{mod_path}.py")
                        } else {
                            format!(
                                "{}/{mod_path}.py",
                                base.to_string_lossy().replace('\\', "/")
                            )
                        };
                        if let Some(dst_id) = by_rel.get(&cand) {
                            if dst_id != &src_id {
                                edges_set.insert((src_id.clone(), dst_id.clone()));
                            }
                            break;
                        }
                    }
                }
            }
        }

        let is_test = Path::new(rel)
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with("test_"));
        let is_portal = rel.starts_with("src/resources/deploy/mission-control/")
            || rel.starts_with("src/python/game-assets/");
        modules.push(json!({
            "id": src_id,
            "kind": "python_module",
            "path": rel,
            "content_sha256": aggregate_sha256(&[(rel.clone(), digest.clone())]),
            "targets": [if is_test { "test" } else { "module" }],
            "portal_member": is_portal,
            "direct_dependencies": [],
            "direct_dependents": [],
            "files": [{
                "path": rel,
                "sha256": digest,
                "lines": text.lines().count(),
                "status": "parsed",
            }],
        }));
    }

    let edges = edges_set
        .into_iter()
        .map(|(from, to)| {
            json!({
                "from": from,
                "to": to,
                "kind": "import",
                "optional": false,
                "target_cfg": null,
            })
        })
        .collect();

    Ok((modules, edges))
}

fn finalize_graph(
    mut modules: Vec<Value>,
    edges: Vec<Value>,
    complete: bool,
    workspace_root: &str,
    global_files: &BTreeMap<String, String>,
    unsupported_paths: Vec<Value>,
    incomplete_reasons: Vec<String>,
) -> Value {
    let mod_ids: BTreeSet<String> = modules
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
        .collect();

    let mut dedup: BTreeMap<(String, String, String, bool, String), Value> = BTreeMap::new();
    for edge in edges {
        let Some(from) = edge.get("from").and_then(Value::as_str) else {
            continue;
        };
        let Some(to) = edge.get("to").and_then(Value::as_str) else {
            continue;
        };
        if from == to || !mod_ids.contains(from) || !mod_ids.contains(to) {
            continue;
        }
        let kind = edge
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("normal")
            .to_string();
        let optional = edge
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let target_cfg = edge.get("target_cfg").cloned().unwrap_or(Value::Null);
        let cfg_key = target_cfg.as_str().unwrap_or("").to_string();
        dedup.insert(
            (
                from.to_string(),
                to.to_string(),
                kind.clone(),
                optional,
                cfg_key,
            ),
            json!({
                "from": from,
                "to": to,
                "kind": kind,
                "optional": optional,
                "target_cfg": target_cfg,
            }),
        );
    }

    let sorted_edges: Vec<Value> = dedup.into_values().collect();
    let mut deps_map: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    let mut rev_map: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    for mid in &mod_ids {
        deps_map.insert(mid.clone(), BTreeMap::new());
        rev_map.insert(mid.clone(), BTreeMap::new());
    }
    for edge in &sorted_edges {
        let from = edge["from"].as_str().unwrap_or("");
        let to = edge["to"].as_str().unwrap_or("");
        let kind = edge["kind"].as_str().unwrap_or("");
        deps_map
            .entry(from.to_string())
            .or_default()
            .entry(to.to_string())
            .or_default()
            .insert(kind.to_string());
        rev_map
            .entry(to.to_string())
            .or_default()
            .entry(from.to_string())
            .or_default()
            .insert(kind.to_string());
    }

    modules.sort_by(|a, b| {
        a.get("id")
            .and_then(Value::as_str)
            .cmp(&b.get("id").and_then(Value::as_str))
    });
    for m in &mut modules {
        let mid = m["id"].as_str().unwrap_or("").to_string();
        let direct_deps: Vec<Value> = deps_map
            .get(&mid)
            .into_iter()
            .flat_map(|d| d.iter())
            .map(|(dst, kinds)| {
                json!({
                    "id": dst,
                    "edge_kinds": kinds.iter().cloned().collect::<Vec<_>>(),
                })
            })
            .collect();
        let direct_rev: Vec<Value> = rev_map
            .get(&mid)
            .into_iter()
            .flat_map(|d| d.iter())
            .map(|(src, kinds)| {
                json!({
                    "id": src,
                    "edge_kinds": kinds.iter().cloned().collect::<Vec<_>>(),
                })
            })
            .collect();
        if let Some(obj) = m.as_object_mut() {
            obj.insert("direct_dependencies".into(), Value::Array(direct_deps));
            obj.insert("direct_dependents".into(), Value::Array(direct_rev));
        }
    }

    let reasons: Vec<String> = incomplete_reasons
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let final_complete = complete && unsupported_paths.is_empty() && reasons.is_empty();
    let mut gf_obj = Map::new();
    for (k, v) in global_files {
        gf_obj.insert(k.clone(), Value::String(v.clone()));
    }

    json!({
        "format_version": 1,
        "workspace_root": workspace_root,
        "complete": final_complete,
        "incomplete_reasons": reasons,
        "global_files": Value::Object(gf_obj),
        "unsupported_paths": unsupported_paths,
        "modules": modules,
        "edges": sorted_edges,
    })
}

fn rel_posix_from_repo(repo_root: &Path, path: &Path) -> Option<String> {
    let repo_canon = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    let path_canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    path_canon
        .strip_prefix(&repo_canon)
        .or_else(|_| path.strip_prefix(repo_root))
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
}

/// Build the canonical `format_version: 1` workspace AST + direct-dependency graph.
pub fn build_ast_graph<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    metadata_override: Option<Value>,
    rust_ast_override: Option<Value>,
) -> Result<Value, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    workspace_graph(
        fs,
        proc,
        repo_root,
        metadata_override,
        rust_ast_override,
        true,
    )
}

/// Build the dependency graph needed for a Cargo build without requiring
/// a complete IDE reference index.
pub(crate) fn build_compilation_graph<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
) -> Result<Value, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut graph = workspace_graph(fs, proc, repo_root, None, None, false)?;
    compiler_inputs::add(fs, repo_root, &mut graph)?;
    graph["graph_kind"] = json!("cargo-compilation");
    Ok(graph)
}

fn workspace_graph<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    metadata_override: Option<Value>,
    rust_ast_override: Option<Value>,
    include_rust_index: bool,
) -> Result<Value, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let rust_root = repo_root.join("src/rust");
    let manifest = rust_root.join("Cargo.toml");
    let metadata = match metadata_override {
        Some(m) => m,
        None => run_cargo_metadata(proc, &manifest)?,
    };
    let rust_ast = match (include_rust_index, rust_ast_override) {
        (true, Some(report)) => report,
        (true, None) => run_forge_ide_ast_graph(proc, &rust_root, &manifest)?,
        (false, _) => Value::Null,
    };

    let mut complete =
        !include_rust_index || rust_ast.get("complete").and_then(Value::as_bool) == Some(true);
    let mut incomplete_reasons: Vec<String> = Vec::new();
    if !complete {
        incomplete_reasons.push("rust_ast_report_incomplete".into());
    }

    let unsupported_paths: Vec<Value> = rust_ast
        .get("unsupported_paths")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !unsupported_paths.is_empty() {
        complete = false;
        incomplete_reasons.push("rust_unsupported_non_utf8_paths".into());
    }

    let mut rust_files_by_repo_path: BTreeMap<String, Value> = BTreeMap::new();
    for f in rust_ast
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let rel_from_rust = f
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_start_matches('/');
        if rel_from_rust.is_empty() {
            complete = false;
            incomplete_reasons.push("rust_empty_file_path".into());
            continue;
        }
        let repo_rel = format!("src/rust/{rel_from_rust}");
        if rust_files_by_repo_path.contains_key(&repo_rel) {
            complete = false;
            incomplete_reasons.push(format!("duplicate_rust_path:{repo_rel}"));
            continue;
        }
        rust_files_by_repo_path.insert(repo_rel, f.clone());
    }

    let packages = metadata
        .get("packages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !include_rust_index
        && (packages.is_empty()
            || packages.iter().any(|package| {
                package["name"].as_str().is_none()
                    || package["manifest_path"].as_str().is_none()
                    || !package["dependencies"].is_array()
            }))
    {
        return Err(RepoToolError::Parse(
            "incomplete Cargo workspace metadata".into(),
        ));
    }
    let workspace_crate_names: BTreeSet<String> = packages
        .iter()
        .filter_map(|p| p.get("name").and_then(Value::as_str).map(String::from))
        .collect();

    let mut crate_dirs: Vec<(String, String)> = Vec::new();
    for pkg in &packages {
        let name = pkg["name"].as_str().unwrap_or("").to_string();
        let manifest_path = PathBuf::from(pkg["manifest_path"].as_str().unwrap_or(""));
        let crate_dir = manifest_path.parent().unwrap_or_else(|| Path::new(""));
        let crate_rel =
            rel_posix_from_repo(repo_root, crate_dir).unwrap_or_else(|| format!("src/rust/{name}"));
        crate_dirs.push((name, crate_rel));
    }
    crate_dirs.sort_by_key(|b| std::cmp::Reverse(b.1.len()));

    let mut files_per_crate: BTreeMap<String, Vec<(String, Value)>> = workspace_crate_names
        .iter()
        .map(|n| (n.clone(), Vec::new()))
        .collect();
    for (repo_rel, fdata) in rust_files_by_repo_path {
        for (crate_name, crate_rel) in &crate_dirs {
            let prefix = format!("{crate_rel}/");
            if repo_rel.starts_with(&prefix) {
                files_per_crate
                    .entry(crate_name.clone())
                    .or_default()
                    .push((repo_rel, fdata));
                break;
            }
        }
    }

    let mut modules: Vec<Value> = Vec::new();
    let mut edges: Vec<Value> = Vec::new();

    let mut sorted_pkgs = packages;
    sorted_pkgs.sort_by(|a, b| {
        a.get("name")
            .and_then(Value::as_str)
            .cmp(&b.get("name").and_then(Value::as_str))
    });

    for pkg in &sorted_pkgs {
        let name = pkg["name"].as_str().unwrap_or("");
        let mod_id = format!("crate:{name}");
        let manifest_path = PathBuf::from(pkg["manifest_path"].as_str().unwrap_or(""));
        let crate_dir = manifest_path.parent().unwrap_or_else(|| Path::new(""));
        let crate_rel =
            rel_posix_from_repo(repo_root, crate_dir).unwrap_or_else(|| format!("src/rust/{name}"));

        let mut target_kinds: BTreeSet<String> = BTreeSet::new();
        let mut target_src_paths: BTreeSet<String> = BTreeSet::new();
        for target in pkg
            .get("targets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            for k in target
                .get("kind")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(ks) = k.as_str() {
                    target_kinds.insert(ks.to_string());
                }
            }
            if let Some(sp) = target.get("src_path").and_then(Value::as_str) {
                if let Some(t_rel) = rel_posix_from_repo(repo_root, Path::new(sp)) {
                    target_src_paths.insert(t_rel);
                }
            }
        }
        let build_rs = crate_dir.join("build.rs");
        if is_file(fs, &build_rs)? {
            target_src_paths.insert(format!("{crate_rel}/build.rs"));
        }

        let mut crate_files: Vec<Value> = Vec::new();
        let mut digest_inputs: Vec<(String, String)> = Vec::new();
        if is_file(fs, &manifest_path)? {
            let bytes = read_bytes(fs, &manifest_path)?;
            digest_inputs.push((format!("{crate_rel}/Cargo.toml"), sha256_hex(&bytes)));
        }

        for (repo_rel, fdata) in files_per_crate.get(name).into_iter().flatten() {
            let inner_rel = repo_rel
                .strip_prefix(&format!("{crate_rel}/"))
                .unwrap_or(repo_rel);
            let status_str = match fdata.get("status") {
                Some(Value::Object(obj)) => obj
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string(),
                Some(Value::String(s)) => s.clone(),
                _ => "parsed".to_string(),
            };
            let imports_truncated = fdata
                .get("imports_truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let references_truncated = fdata
                .get("references_truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let has_item_macros = fdata
                .get("has_item_macros")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let has_dynamic_include = fdata
                .get("has_dynamic_include")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            if status_str != "parsed" {
                complete = false;
                incomplete_reasons.push(format!("rust_status_{status_str}:{repo_rel}"));
            }
            if imports_truncated {
                complete = false;
                incomplete_reasons.push(format!("rust_imports_truncated:{repo_rel}"));
            }
            if references_truncated {
                complete = false;
                incomplete_reasons.push(format!("rust_references_truncated:{repo_rel}"));
            }

            let file_sha = fdata
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            digest_inputs.push((repo_rel.clone(), file_sha.clone()));
            crate_files.push(json!({
                "path": repo_rel,
                "sha256": file_sha,
                "module_path": rust_module_path(name, inner_rel),
                "status": status_str,
                "imports": fdata.get("imports").cloned().unwrap_or_else(|| json!([])),
                "modules": fdata.get("modules").cloned().unwrap_or_else(|| json!([])),
                "includes": fdata.get("includes").cloned().unwrap_or_else(|| json!([])),
                "declarations": fdata.get("declarations").cloned().unwrap_or_else(|| json!([])),
                "file_references": fdata.get("file_references").cloned().unwrap_or_else(|| json!([])),
                "imports_truncated": imports_truncated,
                "references_truncated": references_truncated,
                "has_item_macros": has_item_macros,
                "has_dynamic_include": has_dynamic_include,
            }));
        }

        modules.push(json!({
            "id": mod_id,
            "kind": "rust_crate",
            "path": crate_rel,
            "content_sha256": aggregate_sha256(&digest_inputs),
            "targets": target_kinds.into_iter().collect::<Vec<_>>(),
            "target_src_paths": target_src_paths.into_iter().collect::<Vec<_>>(),
            "portal_member": PORTAL_RUST_CRATES.contains(&name),
            "direct_dependencies": [],
            "direct_dependents": [],
            "files": crate_files,
        }));

        for dep in pkg
            .get("dependencies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(dep_name) = dep.get("name").and_then(Value::as_str) else {
                continue;
            };
            if !include_rust_index && dep.get("source").is_some_and(|source| !source.is_null()) {
                continue;
            }
            if !workspace_crate_names.contains(dep_name) {
                continue;
            }
            edges.push(json!({
                "from": mod_id,
                "to": format!("crate:{dep_name}"),
                "kind": dep.get("kind").and_then(Value::as_str).unwrap_or("normal"),
                "optional": dep.get("optional").and_then(Value::as_bool).unwrap_or(false),
                "target_cfg": dep.get("target").cloned().unwrap_or(Value::Null),
            }));
        }
    }

    // Any remaining Python files (temporary until Phase 5 deletes src/rust/scripts/).
    let (py_mods, py_edges) = scan_remaining_python_modules(fs, repo_root)?;
    modules.extend(py_mods);
    edges.extend(py_edges);

    // Explicit portal UI asset group (`portal:ui-assets`).
    let mut ui_files: Vec<Value> = Vec::new();
    let mut ui_digests: Vec<(String, String)> = Vec::new();
    for rel in UI_ASSET_FILES {
        let full = repo_root.join(rel);
        if is_file(fs, &full)? {
            let digest = sha256_hex(&read_bytes(fs, &full)?);
            ui_digests.push(((*rel).to_string(), digest.clone()));
            ui_files.push(json!({
                "path": rel,
                "sha256": digest,
                "status": "asset",
            }));
        }
    }
    if !ui_files.is_empty() || workspace_crate_names.contains("forge-portal-web") {
        modules.push(json!({
            "id": "portal:ui-assets",
            "kind": "ui_asset_group",
            "path": "src/rust/applications/forge-portal-web/ui",
            "content_sha256": aggregate_sha256(&ui_digests),
            "targets": ["ui-assets"],
            "portal_member": true,
            "direct_dependencies": [],
            "direct_dependents": [],
            "files": ui_files,
        }));
        for &(package, _) in PORTAL_WASM_TARGETS {
            if workspace_crate_names.contains(package) {
                edges.push(json!({
                    "from": "portal:ui-assets",
                    "to": format!("crate:{package}"),
                    "kind": "asset",
                    "optional": false,
                    "target_cfg": null,
                }));
            }
        }
    }

    // Explicit build.rs design doc inputs for `forge-portal-web`.
    let mut doc_files: Vec<Value> = Vec::new();
    let mut doc_digests: Vec<(String, String)> = Vec::new();
    for rel in DESIGN_DOC_FILES {
        let full = repo_root.join(rel);
        if is_file(fs, &full)? {
            let digest = sha256_hex(&read_bytes(fs, &full)?);
            doc_digests.push(((*rel).to_string(), digest.clone()));
            doc_files.push(json!({
                "path": rel,
                "sha256": digest,
                "status": "asset",
            }));
        }
    }
    if !doc_files.is_empty() && workspace_crate_names.contains("forge-portal-web") {
        modules.push(json!({
            "id": "portal:design-docs",
            "kind": "ui_asset_group",
            "path": "docs/design",
            "content_sha256": aggregate_sha256(&doc_digests),
            "targets": ["build-input"],
            "portal_member": true,
            "direct_dependencies": [],
            "direct_dependents": [],
            "files": doc_files,
        }));
        edges.push(json!({
            "from": "crate:forge-portal-web",
            "to": "portal:design-docs",
            "kind": "asset",
            "optional": false,
            "target_cfg": null,
        }));
    }

    let global_digests = collect_global_file_digests(fs, repo_root)?;
    Ok(finalize_graph(
        modules,
        edges,
        complete,
        ".",
        &global_digests,
        unsupported_paths,
        incomplete_reasons,
    ))
}

/// Build and write canonical `ast-graph.yaml` via the filesystem `IoClient`, returning `(path, sha256)`.
pub fn write_ast_graph<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    out_path: Option<&Path>,
) -> Result<(PathBuf, String), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let dest = out_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_ast_output_path(repo_root));
    let graph = build_ast_graph(fs, proc, repo_root, None, None)?;
    let yaml = dump_yaml(&graph)?;
    let bytes = yaml.into_bytes();
    let digest = sha256_hex(&bytes);
    fs.execute(RepoFsRequest::WriteBytes {
        path: dest.clone(),
        bytes,
    })?;
    Ok((dest, digest))
}
