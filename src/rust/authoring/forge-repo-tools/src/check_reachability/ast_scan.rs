//! Non-`#[cfg(test)]` Rust AST scanner for Stage-1 reachability analysis.
//!
//! Parses every production Rust source file under `src/rust` with `syn`, strips
//! `#[cfg(test)]` and `test-doubles` items/expressions, extracts production
//! `PreparedGroup`/`Bridge` registrars, `RouteKey` dispatch routes, JetStream
//! `PullRequest` consumers, `render_template!("contracts/...")` hooks, and
//! builds a static crate/module/symbol call graph rooted at production binaries.

use super::graph::compute_reachable_files;
pub use super::graph::is_registrar_booted;
use super::visitor::ProdFileVisitor;
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use syn::visit::Visit;
use syn::Attribute;

/// Kind of production wiring registrar discovered in non-test Rust code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistrarKind {
    PreparedGroup,
    Bridge,
}

/// One production `PreparedGroup::new` or `Bridge::new` registrar function.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct RegistrarDecl {
    pub kind: RegistrarKind,
    pub crate_name: String,
    pub file: String,
    pub module_path: String,
    pub fn_name: String,
    pub group_id: Option<String>,
    pub is_in_bin: bool,
}

impl RegistrarDecl {
    /// Canonical stable identifier (`<file>::<fn_name>`).
    pub fn key(&self) -> String {
        format!("{}::{}", self.file, self.fn_name)
    }
}

/// One production JetStream `PullRequest` site discovered in non-test code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullSite {
    pub file: String,
    pub crate_name: String,
    pub stream_expr: String,
    pub consumer_expr: String,
}

/// One production `RouteKey::new(...)` site discovered in non-test code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteKeySite {
    pub file: String,
    pub crate_name: String,
    pub destination_expr: String,
}

/// Parsed metadata for one Cargo crate under `src/rust`.
#[derive(Clone, Debug, Default)]
pub struct CrateMeta {
    pub name: String,
    pub ident: String,
    pub dir_rel: String,
    pub deps: BTreeSet<String>,
    pub explicit_bins: BTreeSet<String>,
}

/// Parsed non-test facts for one production Rust file.
#[derive(Clone, Debug, Default)]
pub struct FileFacts {
    pub rel_path: String,
    pub crate_name: String,
    pub crate_ident: String,
    pub module_path: String,
    pub is_bin: bool,
    pub defined_fns: BTreeSet<String>,
    pub defined_types: BTreeSet<String>,
    pub defined_consts: BTreeMap<String, String>,
    /// Resolved relative paths of child `mod foo;` or `#[path = "..."] mod foo;` files.
    pub child_mod_files: BTreeSet<String>,
    pub use_paths: Vec<Vec<String>>,
    pub pub_use_paths: Vec<Vec<String>>,
    pub referenced_idents: BTreeSet<String>,
    pub referenced_paths: BTreeSet<String>,
    pub string_literals: BTreeSet<String>,
    pub template_contracts: BTreeSet<String>,
    pub registrars: Vec<RegistrarDecl>,
    pub pull_sites: Vec<PullSite>,
    pub route_keys: Vec<RouteKeySite>,
}

/// Whole-workspace non-test AST index for reachability checks.
#[derive(Clone, Debug, Default)]
pub struct ProductionIndex {
    pub files_scanned: usize,
    pub bin_files: BTreeSet<String>,
    pub crates: BTreeMap<String, CrateMeta>,
    pub files: BTreeMap<String, FileFacts>,
    pub const_values: BTreeMap<String, BTreeSet<String>>,
    pub reachable_files: BTreeSet<String>,
}

/// Return true if attributes gate an item strictly to tests or test doubles.
pub(crate) fn attrs_are_test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if attr.path().is_ident("test") {
            return true;
        }
        if attr.path().is_ident("cfg") {
            if let Ok(list) = attr.meta.require_list() {
                return cfg_tokens_require_test(&list.tokens.to_string());
            }
        }
        false
    })
}

fn cfg_tokens_require_test(raw: &str) -> bool {
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if compact == "test" {
        return true;
    }
    if compact.contains("not(test)") {
        return false;
    }
    // `cfg(any(test, feature = "test-doubles"))` or `cfg(all(test, ...))` are test-only.
    if compact == "feature=\"test-doubles\"" {
        return true;
    }
    if let Some(inner) = compact
        .strip_prefix("any(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').collect();
        return !parts.is_empty()
            && parts
                .iter()
                .all(|p| *p == "test" || *p == "feature=\"test-doubles\"");
    }
    if let Some(inner) = compact
        .strip_prefix("all(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return inner.split(',').any(|p| p == "test");
    }
    false
}

/// Return true if a file path under `src/rust` is test/example/bench/harness code.
pub(crate) fn is_non_production_rust_file(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    if norm.contains("/tests/")
        || norm.starts_with("tests/")
        || norm.contains("/examples/")
        || norm.contains("/benches/")
        || norm.contains("/target/")
        || norm.ends_with("/tests.rs")
        || norm.ends_with("_test.rs")
        || norm.ends_with("_tests.rs")
        || norm.ends_with("/memory.rs")
        || norm.ends_with("/memory_store.rs")
    {
        return true;
    }
    // `forge-scene` is the BDD test harness crate; `forge-core` and `forge-foundation`
    // define the `PreparedGroup` / `Bridge` / container primitives themselves.
    norm.starts_with("authoring/forge-scene/")
        || norm.starts_with("forge-scene/")
        || norm.starts_with("kernel/forge-core/")
        || norm.starts_with("forge-core/")
        || norm.starts_with("kernel/forge-foundation/")
        || norm.starts_with("forge-foundation/")
}

fn read_utf8<F>(fs: &F, path: &Path) -> Result<String, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ReadBytes(path.to_path_buf()))? {
        RepoFsResponse::Bytes(bytes) => String::from_utf8(bytes)
            .map_err(|e| RepoToolError::Parse(format!("UTF-8 error in {}: {e}", path.display()))),
        _ => Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    }
}

fn walk_files<F>(fs: &F, root: &Path) -> Result<Vec<PathBuf>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::WalkFiles {
        root: root.to_path_buf(),
        skip_dirs: vec![
            "target".into(),
            ".git".into(),
            "node_modules".into(),
            "dist".into(),
        ],
    })? {
        RepoFsResponse::Paths(paths) => Ok(paths),
        _ => Err(RepoToolError::Io("unexpected WalkFiles response".into())),
    }
}

/// Scan all production Rust files under `rust_root` and build the static reachability index.
pub fn scan_production_rust<F>(fs: &F, rust_root: &Path) -> Result<ProductionIndex, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let all_paths = walk_files(fs, rust_root)?;
    let mut crates_by_dir: BTreeMap<String, CrateMeta> = BTreeMap::new();

    for path in &all_paths {
        if path.file_name().and_then(|n| n.to_str()) != Some("Cargo.toml") {
            continue;
        }
        let Ok(rel_manifest) = path.strip_prefix(rust_root) else {
            continue;
        };
        let rel_manifest_str = rel_manifest.to_string_lossy().replace('\\', "/");
        if rel_manifest_str.contains("/tests/") || rel_manifest_str.starts_with("tests/") {
            continue;
        }
        let raw = read_utf8(fs, path)?;
        let Ok(doc) = toml::from_str::<toml::Value>(&raw) else {
            continue;
        };
        let Some(pkg_name) = doc
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
        else {
            continue;
        };
        let dir_rel = rel_manifest
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let mut deps = BTreeSet::new();
        if let Some(table) = doc.get("dependencies").and_then(|d| d.as_table()) {
            for (k, v) in table {
                deps.insert(k.replace('-', "_"));
                if let Some(pkg) = v.get("package").and_then(|p| p.as_str()) {
                    deps.insert(pkg.replace('-', "_"));
                }
            }
        }
        let mut explicit_bins = BTreeSet::new();
        if let Some(bins) = doc.get("bin").and_then(|b| b.as_array()) {
            for bin in bins {
                if let Some(p) = bin.get("path").and_then(|p| p.as_str()) {
                    let full = if dir_rel.is_empty() {
                        p.to_string()
                    } else {
                        format!("{dir_rel}/{p}")
                    };
                    explicit_bins.insert(full.replace('\\', "/"));
                }
            }
        }
        let meta = CrateMeta {
            name: pkg_name.to_string(),
            ident: pkg_name.replace('-', "_"),
            dir_rel: dir_rel.clone(),
            deps,
            explicit_bins,
        };
        crates_by_dir.insert(dir_rel, meta);
    }

    let mut index = ProductionIndex::default();
    for meta in crates_by_dir.values() {
        index.crates.insert(meta.ident.clone(), meta.clone());
    }

    for path in &all_paths {
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let Ok(rel_path) = path.strip_prefix(rust_root) else {
            continue;
        };
        let rel = rel_path.to_string_lossy().replace('\\', "/");
        if is_non_production_rust_file(&rel) {
            continue;
        }
        let Some(owner) = owning_crate(&rel, &crates_by_dir) else {
            continue;
        };
        let raw = read_utf8(fs, path)?;
        let Ok(parsed) = syn::parse_file(&raw) else {
            continue;
        };

        let is_bin = is_binary_source(&rel, owner);
        let module_path = derive_module_path(&rel, &owner.dir_rel);
        let mut visitor = ProdFileVisitor::new(
            rel.clone(),
            owner.name.clone(),
            owner.ident.clone(),
            module_path,
            is_bin,
        );
        visitor.visit_file(&parsed);
        let facts = visitor.finish();

        index.files_scanned += 1;
        if facts.is_bin {
            index.bin_files.insert(rel.clone());
        }
        for (name, val) in &facts.defined_consts {
            index
                .const_values
                .entry(name.clone())
                .or_default()
                .insert(val.clone());
        }
        index.files.insert(rel, facts);
    }

    index.reachable_files = compute_reachable_files(&index);
    Ok(index)
}

fn owning_crate<'a>(
    rel: &str,
    crates_by_dir: &'a BTreeMap<String, CrateMeta>,
) -> Option<&'a CrateMeta> {
    crates_by_dir
        .iter()
        .filter(|(dir, _)| {
            dir.is_empty() || rel == dir.as_str() || rel.starts_with(&format!("{dir}/"))
        })
        .max_by_key(|(dir, _)| dir.len())
        .map(|(_, meta)| meta)
}

fn is_binary_source(rel: &str, owner: &CrateMeta) -> bool {
    if owner.explicit_bins.contains(rel) {
        return true;
    }
    let within = if owner.dir_rel.is_empty() {
        rel
    } else {
        rel.strip_prefix(&format!("{}/", owner.dir_rel))
            .unwrap_or(rel)
    };
    within == "src/main.rs" || within.starts_with("src/bin/") || within.contains("/bin/")
}

fn derive_module_path(rel: &str, crate_dir: &str) -> String {
    let within = if crate_dir.is_empty() {
        rel
    } else {
        rel.strip_prefix(&format!("{crate_dir}/")).unwrap_or(rel)
    };
    let trimmed = within.strip_prefix("src/").unwrap_or(within);
    let no_ext = trimmed.strip_suffix(".rs").unwrap_or(trimmed);
    let no_mod = no_ext
        .strip_suffix("/mod")
        .or_else(|| (no_ext == "lib" || no_ext == "main").then_some(""))
        .unwrap_or(no_ext);
    no_mod.replace('/', "::")
}
