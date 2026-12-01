//! Pre-compile Rust workspace import and `pub use` checker (port of `check_imports.py`).
//!
//! Enforces rules R1–R8 over the `syn`-parsed `WorkspaceGraph`:
//! - R1 (`unresolved-import`): import names a non-existent module or item
//! - R2 (`visibility`): import crosses a visibility boundary
//! - R3 (`lib-shape`): `src/lib.rs` defines items instead of `mod` + `use`/`pub use` only
//! - R4 (`unreachable-pub`, warn): `pub` item unreachable from its crate root
//! - R5 (`name-collision`): duplicate binding in same namespace in one module
//! - R6 (`re-export-privacy`): `pub use` widens visibility beyond its target
//! - R7 (`missing-module`): `mod foo;` has no backing file (warn if `#[cfg]`-gated)
//! - R8 (`orphan-file`, warn): `.rs` file not reached from any crate root

use crate::check_process_exec::is_strictly_cfg_test;
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use crate::rust_syntax::{
    build_workspace_graph, ItemDecl, ModDeclInfo, ModuleInfo, WorkspaceGraph, STD_ROOTS,
};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

/// A single finding reported by the workspace import checker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportFinding {
    pub rule: String,
    pub level: String,
    pub file: String,
    pub line: usize,
    pub module: String,
    pub message: String,
}

impl ImportFinding {
    fn new(
        rule: &str,
        level: &str,
        file: impl Into<String>,
        line: usize,
        module: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            rule: rule.to_string(),
            level: level.to_string(),
            file: file.into(),
            line,
            module: module.into(),
            message: message.into(),
        }
    }
}

fn vis_rank(visibility: &str) -> u8 {
    match visibility {
        "" => 0,
        "pub(super)" => 1,
        "pub(crate)" => 2,
        "pub" => 3,
        other if other.starts_with("pub(in ") => 1,
        _ => 0,
    }
}

fn namespace_of(kind: &str) -> &'static str {
    match kind {
        "fn" | "const" | "static" => "value",
        "macro" => "macro",
        _ => "type",
    }
}

fn is_descendant(module: &str, ancestor: &str) -> bool {
    module == ancestor
        || (module.len() > ancestor.len()
            && module.starts_with(ancestor)
            && module.as_bytes()[ancestor.len()..].starts_with(b"::"))
}

fn cfg_is_test_only(cfg: Option<&str>) -> bool {
    cfg.is_some_and(is_strictly_cfg_test)
}

fn parent_module(module: &str) -> &str {
    module.rsplit_once("::").map(|(p, _)| p).unwrap_or(module)
}

fn cfgs_collide(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, _) | (_, None) => true,
        (Some(x), Some(y)) => x.replace(' ', "") == y.replace(' ', ""),
    }
}

#[derive(Clone, Debug)]
enum Resolved {
    Item(String, ItemDecl),
    Module(String),
    External,
    Macro,
}

struct Index<'a> {
    modules: &'a BTreeMap<String, ModuleInfo>,
    crates: BTreeSet<String>,
    items: BTreeMap<String, BTreeMap<String, ItemDecl>>,
    children: BTreeMap<String, BTreeMap<String, String>>,
    mod_decl: BTreeMap<String, ModDeclInfo>,
}

impl<'a> Index<'a> {
    fn new(graph: &'a WorkspaceGraph) -> Self {
        let crates: BTreeSet<String> = graph.crates.iter().cloned().collect();
        let mut items: BTreeMap<String, BTreeMap<String, ItemDecl>> = BTreeMap::new();
        for (name, m) in &graph.modules {
            let mut map = BTreeMap::new();
            for it in &m.items {
                map.insert(it.name.clone(), it.clone());
            }
            items.insert(name.clone(), map);
        }

        // #[macro_export] macros live at the crate root and are public there.
        let snapshot: Vec<(String, ItemDecl)> = items
            .iter()
            .flat_map(|(m, map)| {
                map.values()
                    .filter(|it| it.macro_export)
                    .map(|it| (m.clone(), it.clone()))
            })
            .collect();

        let mut children: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for name in graph.modules.keys() {
            if let Some((parent, child)) = name.rsplit_once("::") {
                children
                    .entry(parent.to_string())
                    .or_default()
                    .insert(child.to_string(), name.clone());
            }
        }

        let mut mod_decl: BTreeMap<String, ModDeclInfo> = BTreeMap::new();
        for m in graph.modules.values() {
            for decl in &m.mods {
                mod_decl.insert(decl.declared.clone(), decl.clone());
            }
        }

        let mut idx = Self {
            modules: &graph.modules,
            crates,
            items,
            children,
            mod_decl,
        };

        for (module, mut item) in snapshot {
            let root = idx.root_of(&module).to_string();
            item.visibility = "pub".to_string();
            idx.items
                .entry(root)
                .or_default()
                .insert(item.name.clone(), item);
        }

        idx
    }

    fn root_of<'b>(&'b self, module: &'b str) -> &'b str {
        if let Some(m) = self.modules.get(module) {
            if !m.root.is_empty() {
                return &m.root;
            }
        }
        self.crate_of(module)
    }

    fn crate_of<'b>(&self, module: &'b str) -> &'b str {
        module.split_once("::").map(|(c, _)| c).unwrap_or(module)
    }

    fn is_lib_module(&self, module: &str) -> bool {
        self.root_of(module) == self.crate_of(module)
    }

    fn is_cfg_test(&self, module: &str) -> bool {
        let segments: Vec<&str> = module.split("::").collect();
        for cut in 2..=segments.len() {
            let prefix = segments[..cut].join("::");
            if let Some(decl) = self.mod_decl.get(&prefix) {
                if cfg_is_test_only(decl.cfg.as_deref()) {
                    return true;
                }
            }
        }
        false
    }

    fn is_visible(&self, visibility: &str, container: &str, importer: &str) -> bool {
        match visibility {
            "pub" => true,
            "" => is_descendant(importer, container),
            "pub(crate)" => self.crate_of(importer) == self.crate_of(container),
            "pub(super)" => is_descendant(importer, parent_module(container)),
            other if other.starts_with("pub(in ") && other.ends_with(')') => {
                let raw_scope = &other["pub(in ".len()..other.len() - 1];
                let c = self.crate_of(container);
                let scope = if let Some(rest) = raw_scope.strip_prefix("crate::") {
                    format!("{c}::{rest}")
                } else if raw_scope == "crate" {
                    c.to_string()
                } else if raw_scope.starts_with(c) {
                    raw_scope.to_string()
                } else {
                    format!("{container}::{raw_scope}")
                };
                is_descendant(importer, &scope)
            }
            _ => true,
        }
    }

    fn is_module_visible(&self, module: &str, importer: &str) -> bool {
        if module == importer || is_descendant(importer, module) {
            return true;
        }
        let segments: Vec<&str> = module.split("::").collect();
        for cut in 2..=segments.len() {
            let prefix = segments[..cut].join("::");
            let Some(decl) = self.mod_decl.get(&prefix) else {
                continue;
            };
            let container = segments[..cut - 1].join("::");
            if !self.is_visible(&decl.visibility, &container, importer) {
                return false;
            }
        }
        true
    }

    fn resolve_in_module(
        &self,
        module: &str,
        name: &str,
        importer: &str,
        seen: &BTreeSet<(String, String)>,
    ) -> Option<Resolved> {
        let key = (module.to_string(), name.to_string());
        if seen.contains(&key) {
            return None;
        }
        let mut next_seen = seen.clone();
        next_seen.insert(key);

        let m = self.modules.get(module)?;
        if let Some(it) = self.items.get(module).and_then(|map| map.get(name)) {
            return Some(Resolved::Item(module.to_string(), it.clone()));
        }
        if let Some(child) = self.children.get(module).and_then(|map| map.get(name)) {
            return Some(Resolved::Module(child.clone()));
        }
        for mac in &m.macros {
            if mac.first_ident.as_deref() == Some(name) || mac.name == "render_template" {
                return Some(Resolved::Macro);
            }
        }
        for imp in &m.imports {
            if !imp.visibility.starts_with("pub") && importer != module {
                continue;
            }
            if imp.glob {
                if imp.target.is_empty() || !self.modules.contains_key(&imp.target) {
                    continue;
                }
                if let Some(found) = self.resolve_in_module(&imp.target, name, importer, &next_seen)
                {
                    match &found {
                        Resolved::Item(def_mod, it) => {
                            if it.visibility == "pub"
                                || (it.visibility == "pub(crate)"
                                    && self.crate_of(importer) == self.crate_of(def_mod))
                            {
                                return Some(found);
                            }
                        }
                        _ => return Some(found),
                    }
                }
                continue;
            }
            let bound = if imp.is_self {
                if imp.path.len() >= 2 {
                    Some(imp.path[imp.path.len() - 2].as_str())
                } else {
                    None
                }
            } else {
                imp.alias
                    .as_deref()
                    .or_else(|| imp.path.last().map(String::as_str))
            };
            if bound != Some(name) || imp.path.is_empty() {
                continue;
            }
            if let Some(resolved) = self.resolve_path_with_seen(&imp.path, module, &next_seen) {
                return Some(resolved);
            }
        }
        None
    }

    fn resolve_path(&self, path: &[String], from_module: &str) -> Option<Resolved> {
        self.resolve_path_with_seen(path, from_module, &BTreeSet::new())
    }

    fn resolve_path_with_seen(
        &self,
        path: &[String],
        from_module: &str,
        seen: &BTreeSet<(String, String)>,
    ) -> Option<Resolved> {
        if path.is_empty() {
            return None;
        }
        let root = self.root_of(from_module);
        let head = path[0].as_str();
        let (mut current, rest): (String, &[String]) = if head.is_empty() || head == "crate" {
            (root.to_string(), &path[1..])
        } else if head == "self" {
            (from_module.to_string(), &path[1..])
        } else if head == "super" {
            let ups = path.iter().take_while(|s| s.as_str() == "super").count();
            let segments: Vec<&str> = from_module.split("::").collect();
            let root_len = root.split("::").count();
            if segments.len() < ups || segments.len() - ups < root_len {
                return None;
            }
            (segments[..segments.len() - ups].join("::"), &path[ups..])
        } else {
            let norm = head.replace('-', "_");
            if self.crates.contains(head) || self.crates.contains(&norm) {
                (norm, &path[1..])
            } else if STD_ROOTS.contains(&head) {
                return Some(Resolved::External);
            } else if let Some(child) = self.children.get(from_module).and_then(|map| map.get(head))
            {
                (child.clone(), &path[1..])
            } else {
                return Some(Resolved::External);
            }
        };

        if !self.modules.contains_key(&current) {
            return None;
        }
        if rest.is_empty() {
            return Some(Resolved::Module(current));
        }
        for segment in &rest[..rest.len() - 1] {
            let found = self.resolve_in_module(&current, segment, from_module, seen)?;
            match found {
                Resolved::Module(next_mod) => current = next_mod,
                Resolved::Macro => return Some(Resolved::Macro),
                _ => return None,
            }
        }
        let leaf = rest.last()?.as_str();
        if leaf == "self" || leaf == "*" {
            return Some(Resolved::Module(current));
        }
        self.resolve_in_module(&current, leaf, from_module, seen)
    }
}

/// Run R1–R8 import checks over a workspace directory via the `IoClient` port.
pub fn check_workspace_imports<F>(
    fs: &F,
    rust_root: &Path,
) -> Result<Vec<ImportFinding>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let graph = build_workspace_graph(fs, rust_root)?;
    if graph.crates.is_empty() || graph.modules.is_empty() {
        return Err(RepoToolError::Violation(format!(
            "vacuous scan: 0 Rust crates/modules scanned under {}",
            rust_root.display()
        )));
    }
    Ok(check_graph_imports(&graph))
}

/// Run R1–R8 import checks over an already-built `WorkspaceGraph`.
pub fn check_graph_imports(graph: &WorkspaceGraph) -> Vec<ImportFinding> {
    let index = Index::new(graph);
    let mut findings = Vec::new();
    for err in &graph.errors {
        findings.push(ImportFinding::new(
            "R0",
            "error",
            &err.file,
            err.line,
            "",
            format!("parse error prevented full import check: {}", err.message),
        ));
    }
    findings.extend(check_imports_r1_r2(&index));
    findings.extend(check_lib_shape_r3(&index));
    findings.extend(check_collisions_r5(&index));
    findings.extend(check_reexport_privacy_r6(&index));
    findings.extend(check_unreachable_pub_r4(&index));

    for m in &graph.missing_modules {
        let level = if m.cfg.is_some() { "warn" } else { "error" };
        findings.push(ImportFinding::new(
            "R7",
            level,
            &m.file,
            m.line,
            &m.module,
            format!("declared module `{}` has no file", m.name),
        ));
    }
    for rel in &graph.orphans {
        findings.push(ImportFinding::new(
            "R8",
            "warn",
            rel,
            1,
            "",
            "file is not in any module tree (no root declares it)",
        ));
    }

    findings.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.line.cmp(&b.line))
            .then(a.rule.cmp(&b.rule))
    });
    findings
}

fn check_imports_r1_r2(index: &Index<'_>) -> Vec<ImportFinding> {
    let mut findings = Vec::new();
    for (module, m) in index.modules {
        for imp in &m.imports {
            if imp.kind == "std" || imp.kind == "external" {
                continue;
            }
            let resolved = index.resolve_path(&imp.path, module);
            let mut label = imp.path.join("::");
            if imp.glob {
                label.push_str("::*");
            }
            let Some(resolved) = resolved else {
                findings.push(ImportFinding::new(
                    "R1",
                    "error",
                    &m.file,
                    imp.line,
                    module,
                    format!("unresolved import `{label}`: no such module or item"),
                ));
                continue;
            };
            match resolved {
                Resolved::External | Resolved::Macro => continue,
                Resolved::Module(target_mod) => {
                    if !index.is_module_visible(&target_mod, module) {
                        let prefix = if imp.glob { "glob import" } else { "import" };
                        findings.push(ImportFinding::new(
                            "R2",
                            "error",
                            &m.file,
                            imp.line,
                            module,
                            format!(
                                "{prefix} `{label}`: module `{target_mod}` is not visible here"
                            ),
                        ));
                    }
                }
                Resolved::Item(def_module, item) => {
                    if imp.glob {
                        if !index.is_module_visible(&def_module, module) {
                            findings.push(ImportFinding::new(
                                "R2",
                                "error",
                                &m.file,
                                imp.line,
                                module,
                                format!(
                                    "glob import `{label}`: module `{def_module}` is not visible here"
                                ),
                            ));
                        }
                        continue;
                    }
                    if !index.is_visible(&item.visibility, &def_module, module) {
                        let vis_label = if item.visibility.is_empty() {
                            "private"
                        } else {
                            &item.visibility
                        };
                        findings.push(ImportFinding::new(
                            "R2",
                            "error",
                            &m.file,
                            imp.line,
                            module,
                            format!(
                                "import `{label}`: `{}` is {vis_label} in `{def_module}` and not visible here",
                                item.name
                            ),
                        ));
                    }
                }
            }
        }
    }
    findings
}

fn check_lib_shape_r3(index: &Index<'_>) -> Vec<ImportFinding> {
    let mut findings = Vec::new();
    for (module, m) in index.modules {
        if !m.file.ends_with("/src/lib.rs") {
            continue;
        }
        for item in &m.items {
            if item.in_inline_mod || item.proc_macro {
                continue;
            }
            findings.push(ImportFinding::new(
                "R3",
                "error",
                &m.file,
                item.line,
                module,
                format!(
                    "lib.rs defines `{}` ({}); move it to a module file and re-export it",
                    item.name, item.kind
                ),
            ));
        }
    }
    findings
}

fn check_collisions_r5(index: &Index<'_>) -> Vec<ImportFinding> {
    let mut findings = Vec::new();
    for (module, m) in index.modules {
        let mut bound: BTreeMap<(String, &'static str), (String, usize, Option<String>)> =
            BTreeMap::new();

        let mut bind = |name: String,
                        ns: &'static str,
                        what: String,
                        line: usize,
                        cfg: Option<&str>| {
            let key = (name.clone(), ns);
            if let Some((prev_what, prev_line, prev_cfg)) = bound.get(&key) {
                if cfgs_collide(prev_cfg.as_deref(), cfg) {
                    findings.push(ImportFinding::new(
                        "R5",
                        "error",
                        &m.file,
                        line,
                        module,
                        format!(
                            "`{name}` ({ns}) is bound twice: {prev_what} (line {prev_line}) and {what}"
                        ),
                    ));
                }
            } else {
                bound.insert(key, (what, line, cfg.map(String::from)));
            }
        };

        for item in &m.items {
            bind(
                item.name.clone(),
                namespace_of(&item.kind),
                format!("{} `{}`", item.kind, item.name),
                item.line,
                item.cfg.as_deref(),
            );
        }
        for imp in &m.imports {
            if imp.local || imp.glob {
                continue;
            }
            let (name, ns) = if imp.is_self {
                let n = if imp.path.len() >= 2 {
                    Some(imp.path[imp.path.len() - 2].clone())
                } else {
                    None
                };
                (n, "type")
            } else {
                let n = imp.alias.clone().or_else(|| imp.path.last().cloned());
                let resolved = index.resolve_path(&imp.path, module);
                let ns = match resolved {
                    None | Some(Resolved::External) | Some(Resolved::Macro) => continue,
                    Some(Resolved::Module(_)) => "type",
                    Some(Resolved::Item(_, it)) => namespace_of(&it.kind),
                };
                (n, ns)
            };
            if let Some(name) = name {
                bind(
                    name,
                    ns,
                    format!("import `{}`", imp.path.join("::")),
                    imp.line,
                    imp.cfg.as_deref(),
                );
            }
        }
    }
    findings
}

fn check_reexport_privacy_r6(index: &Index<'_>) -> Vec<ImportFinding> {
    let mut findings = Vec::new();
    for (module, m) in index.modules {
        for imp in &m.imports {
            if !imp.visibility.starts_with("pub") || imp.glob {
                continue;
            }
            let resolved = index.resolve_path(&imp.path, module);
            let label = imp.path.join("::");
            let (target_vis, target_what) = match resolved {
                None | Some(Resolved::External) | Some(Resolved::Macro) => continue,
                Some(Resolved::Module(target_mod)) => {
                    let vis = index
                        .mod_decl
                        .get(&target_mod)
                        .map(|d| d.visibility.clone())
                        .unwrap_or_else(|| "pub".to_string());
                    (vis, format!("module `{target_mod}`"))
                }
                Some(Resolved::Item(def_mod, it)) => {
                    (it.visibility, format!("`{}` in `{def_mod}`", it.name))
                }
            };
            if vis_rank(&imp.visibility) > vis_rank(&target_vis) {
                let vis_label = if target_vis.is_empty() {
                    "private"
                } else {
                    &target_vis
                };
                findings.push(ImportFinding::new(
                    "R6",
                    "error",
                    &m.file,
                    imp.line,
                    module,
                    format!(
                        "`{} use {label}` widens visibility: {target_what} is {vis_label}",
                        imp.visibility
                    ),
                ));
            }
        }
    }
    findings
}

fn public_surface(index: &Index<'_>, root: &str) -> BTreeSet<(String, String)> {
    let mut surface: BTreeSet<(String, String)> = BTreeSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut seen_mods: BTreeSet<String> = BTreeSet::new();
    queue.push_back(root.to_string());

    while let Some(module) = queue.pop_front() {
        if !seen_mods.insert(module.clone()) {
            continue;
        }
        let Some(m) = index.modules.get(&module) else {
            continue;
        };
        for item in &m.items {
            if item.visibility == "pub" && !cfg_is_test_only(item.cfg.as_deref()) {
                surface.insert((module.clone(), item.name.clone()));
            }
        }
        for decl in &m.mods {
            if decl.visibility == "pub" && !cfg_is_test_only(decl.cfg.as_deref()) {
                queue.push_back(decl.declared.clone());
            }
        }
        for imp in &m.imports {
            if !imp.visibility.starts_with("pub") || cfg_is_test_only(imp.cfg.as_deref()) {
                continue;
            }
            if imp.glob {
                if index.modules.contains_key(&imp.target) {
                    queue.push_back(imp.target.clone());
                }
                continue;
            }
            match index.resolve_path(&imp.path, &module) {
                Some(Resolved::Module(target_mod)) => queue.push_back(target_mod),
                Some(Resolved::Item(def_mod, item)) => {
                    surface.insert((def_mod, item.name));
                }
                _ => {}
            }
        }
    }
    surface
}

fn check_unreachable_pub_r4(index: &Index<'_>) -> Vec<ImportFinding> {
    let mut findings = Vec::new();
    let roots: BTreeSet<String> = index
        .modules
        .keys()
        .filter(|m| index.is_lib_module(m))
        .map(|m| index.root_of(m).to_string())
        .collect();
    let surfaces: BTreeMap<String, BTreeSet<(String, String)>> = roots
        .iter()
        .map(|r| (r.clone(), public_surface(index, r)))
        .collect();

    for (module, m) in index.modules {
        if !index.is_lib_module(module) {
            continue;
        }
        if module.split("::").any(|seg| seg == "tests") {
            continue;
        }
        if index.is_cfg_test(module) {
            continue;
        }
        let root = index.root_of(module);
        let Some(surface) = surfaces.get(root) else {
            continue;
        };
        for item in &m.items {
            if item.visibility != "pub" || item.no_mangle || cfg_is_test_only(item.cfg.as_deref()) {
                continue;
            }
            if !surface.contains(&(module.clone(), item.name.clone())) {
                findings.push(ImportFinding::new(
                    "R4",
                    "warn",
                    &m.file,
                    item.line,
                    module,
                    format!(
                        "`{}` is pub but unreachable from the crate root (private module, no re-export)",
                        item.name
                    ),
                ));
            }
        }
    }
    findings
}

#[cfg(test)]
#[path = "check_imports_test.rs"]
mod tests;
