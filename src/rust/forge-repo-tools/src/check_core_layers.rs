//! `forge-core` internal layer DAG guard (port of `check_core_layers.py`).
//!
//! Resolves imports, aliases, globs, and qualified body paths across `forge-core`
//! using `rust_syntax` and `proc_macro2` tokens. Ambiguous aliases, root globs,
//! `include!`, and incomplete source graphs fail closed.

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use crate::rust_syntax::{
    build_workspace_graph, parse_rust_source, ImportDecl, ModuleInfo, WorkspaceGraph, STD_ROOTS,
};
use forge_core::io_client::IoClient;
use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::str::FromStr;

const CRATE: &str = "forge_core";

fn allowed_layers(layer: &str) -> Option<&'static [&'static str]> {
    match layer {
        "provider" | "io_client" | "command" | "ingress" | "bootstrap" => Some(&[]),
        "task" => Some(&["io_client", "provider"]),
        "bridge" => Some(&["ingress", "io_client", "provider", "task"]),
        "access" => Some(&["ingress"]),
        _ => None,
    }
}

fn known_layers() -> BTreeSet<&'static str> {
    [
        "provider",
        "io_client",
        "command",
        "ingress",
        "bootstrap",
        "task",
        "bridge",
        "access",
    ]
    .into_iter()
    .collect()
}

/// A single finding reported by the `forge-core` layer checker.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct CoreLayerFinding {
    pub file: String,
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Target {
    module: String,
    is_module: bool,
    origins: BTreeSet<String>,
}

#[derive(Clone, Debug)]
struct ScopeNode {
    module: String,
    parent: Option<usize>,
    imports: Vec<ImportDecl>,
}

#[derive(Clone, Debug)]
struct RecordedUse {
    scope_id: usize,
    imp: ImportDecl,
    line: usize,
}

#[derive(Clone, Debug)]
struct RecordedPath {
    scope_id: usize,
    path: Vec<String>,
    line: usize,
}

#[derive(Clone, Debug)]
struct FileScan {
    file: String,
    uses: Vec<RecordedUse>,
    paths: Vec<RecordedPath>,
}

fn owner(module: &str) -> Option<&str> {
    let mut parts = module.split("::");
    if parts.next() == Some(CRATE) {
        parts.next()
    } else {
        None
    }
}

fn bound_name(imp: &ImportDecl) -> Option<&str> {
    if let Some(alias) = &imp.alias {
        return Some(alias.as_str());
    }
    if imp.path.last().map(String::as_str) == Some("self") {
        if imp.path.len() >= 2 {
            Some(imp.path[imp.path.len() - 2].as_str())
        } else {
            None
        }
    } else {
        imp.path.last().map(String::as_str)
    }
}

struct LayersChecker<'a, F> {
    fs: &'a F,
    crate_dir: &'a Path,
    graph: WorkspaceGraph,
    modules: BTreeMap<String, ModuleInfo>,
    findings: BTreeSet<CoreLayerFinding>,
    scopes: Vec<ScopeNode>,
    scans: Vec<FileScan>,
    self_aliases: BTreeSet<String>,
}

impl<'a, F> LayersChecker<'a, F>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    fn new(fs: &'a F, crate_dir: &'a Path) -> Result<Self, RepoToolError> {
        let graph = build_workspace_graph(fs, crate_dir)?;
        let modules = graph
            .modules
            .iter()
            .filter(|(_, m)| m.root == CRATE)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Ok(Self {
            fs,
            crate_dir,
            graph,
            modules,
            findings: BTreeSet::new(),
            scopes: Vec::new(),
            scans: Vec::new(),
            self_aliases: BTreeSet::new(),
        })
    }

    fn report(&mut self, file: impl Into<String>, line: usize, message: impl Into<String>) {
        self.findings.insert(CoreLayerFinding {
            file: file.into(),
            line,
            message: message.into(),
        });
    }

    fn target(&self, module: &str) -> Target {
        let mut origins = BTreeSet::new();
        if let Some(layer) = owner(module) {
            origins.insert(layer.to_string());
        }
        Target {
            module: module.to_string(),
            is_module: true,
            origins,
        }
    }

    fn scope_imports(&self, module: &str, scope_id: Option<usize>) -> Vec<Vec<ImportDecl>> {
        let mut groups = Vec::new();
        let mut cur = scope_id;
        while let Some(id) = cur {
            let node = &self.scopes[id];
            if node.module != module {
                break;
            }
            groups.push(node.imports.clone());
            cur = node.parent;
        }
        let mod_imports = self
            .modules
            .get(module)
            .map(|m| {
                m.imports
                    .iter()
                    .filter(|imp| !imp.local)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        groups.push(mod_imports);
        groups
    }

    fn resolve_name(
        &self,
        module: &str,
        name: &str,
        scope_id: Option<usize>,
        seen: &BTreeSet<(String, String, Option<usize>)>,
    ) -> Result<Option<Target>, String> {
        let key = (module.to_string(), name.to_string(), scope_id);
        if seen.contains(&key) {
            return Err(format!("cyclic or ambiguous import alias: {name}"));
        }
        let mut next_seen = seen.clone();
        next_seen.insert(key);

        let groups = self.scope_imports(module, scope_id);
        for group in &groups {
            let named: Vec<&ImportDecl> = group
                .iter()
                .filter(|imp| !imp.glob && bound_name(imp) == Some(name))
                .collect();
            if !named.is_empty() {
                let mut targets: BTreeSet<Option<Target>> = BTreeSet::new();
                for imp in named {
                    targets.insert(self.resolve_path(&imp.path, module, scope_id, &next_seen)?);
                }
                if targets.len() != 1 {
                    return Err(format!("ambiguous import alias: {name}"));
                }
                return Ok(targets.into_iter().next().flatten());
            }
        }

        let child = format!("{module}::{name}");
        if self.modules.contains_key(&child) {
            return Ok(Some(self.target(&child)));
        }
        if self.self_aliases.contains(name) {
            return Ok(Some(self.target(CRATE)));
        }
        if self
            .modules
            .get(module)
            .is_some_and(|m| m.items.iter().any(|it| it.name == name))
        {
            let mut t = self.target(module);
            t.is_module = false;
            return Ok(Some(t));
        }
        if STD_ROOTS.contains(&name) {
            return Ok(None);
        }

        let mut found: BTreeSet<Target> = BTreeSet::new();
        for group in &groups {
            for imp in group {
                if !imp.glob {
                    continue;
                }
                let Some(target) = self.resolve_path(&imp.path, module, scope_id, &next_seen)?
                else {
                    continue;
                };
                if target.is_module {
                    if let Some(item) = self.resolve_name(&target.module, name, None, &next_seen)? {
                        let mut merged = item.origins;
                        merged.extend(target.origins.iter().cloned());
                        found.insert(Target {
                            module: item.module,
                            is_module: item.is_module,
                            origins: merged,
                        });
                    }
                }
            }
        }
        if found.len() > 1 {
            return Err(format!("ambiguous glob import: {name}"));
        }
        Ok(found.into_iter().next())
    }

    fn resolve_path(
        &self,
        path: &[String],
        module: &str,
        scope_id: Option<usize>,
        seen: &BTreeSet<(String, String, Option<usize>)>,
    ) -> Result<Option<Target>, String> {
        if path.is_empty() {
            return Ok(None);
        }
        let head = path[0].as_str();
        let (mut target, rest): (Option<Target>, &[String]) =
            if head == "crate" || head == CRATE || head.is_empty() {
                (Some(self.target(CRATE)), &path[1..])
            } else if head == "self" {
                (Some(self.target(module)), &path[1..])
            } else if head == "super" {
                let mut parts: Vec<&str> = module.split("::").collect();
                let mut idx = 0usize;
                while idx < path.len() && path[idx] == "super" {
                    if parts.len() == 1 {
                        return Err("super path escapes the core crate".into());
                    }
                    parts.pop();
                    idx += 1;
                }
                (Some(self.target(&parts.join("::"))), &path[idx..])
            } else {
                (self.resolve_name(module, head, scope_id, seen)?, &path[1..])
            };

        for segment in rest {
            let Some(cur) = target.as_ref() else {
                break;
            };
            if !cur.is_module {
                break;
            }
            if segment == "self" || segment == "*" {
                continue;
            }
            let found = self.resolve_name(&cur.module, segment, None, seen)?;
            match found {
                None => {
                    target = Some(Target {
                        module: cur.module.clone(),
                        is_module: false,
                        origins: cur.origins.clone(),
                    });
                }
                Some(f) => {
                    let mut merged = cur.origins.clone();
                    merged.extend(f.origins);
                    target = Some(Target {
                        module: f.module,
                        is_module: f.is_module,
                        origins: merged,
                    });
                }
            }
        }
        Ok(target)
    }

    fn check_edge(
        &mut self,
        module: &str,
        path: &[String],
        scope_id: usize,
        file: &str,
        line: usize,
        glob: bool,
    ) {
        let Some(source) = owner(module) else {
            return;
        };
        let Some(allowed) = allowed_layers(source) else {
            return;
        };
        let resolved = match self.resolve_path(path, module, Some(scope_id), &BTreeSet::new()) {
            Ok(v) => v,
            Err(err) => {
                self.report(file, line, err);
                return;
            }
        };
        let Some(target) = resolved else {
            return;
        };
        if glob && target.module == CRATE {
            self.report(
                file,
                line,
                "root glob hides layer dependencies; import named core modules",
            );
            return;
        }
        for dest in target.origins {
            if dest == source {
                continue;
            }
            if !allowed.contains(&dest.as_str()) {
                self.report(
                    file,
                    line,
                    format!("forbidden core layer edge: {source} -> {dest}"),
                );
            }
        }
    }

    fn scan_file(&mut self, file: &str, base_module: &str) -> Result<(), RepoToolError> {
        let full = self.crate_dir.join(file);
        let bytes = match self.fs.execute(RepoFsRequest::ReadBytes(full))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        let text = String::from_utf8_lossy(&bytes);
        let stream = match TokenStream::from_str(&text) {
            Ok(s) => s,
            Err(e) => {
                self.report(
                    file,
                    e.span().start().line,
                    format!("incomplete Rust source graph: {e}"),
                );
                return Ok(());
            }
        };

        let root_scope = self.scopes.len();
        self.scopes.push(ScopeNode {
            module: base_module.to_string(),
            parent: None,
            imports: Vec::new(),
        });

        let mut scan = FileScan {
            file: file.to_string(),
            uses: Vec::new(),
            paths: Vec::new(),
        };
        self.scan_stream(file, stream, root_scope, &mut scan);
        self.scans.push(scan);
        Ok(())
    }

    fn scan_stream(
        &mut self,
        file: &str,
        stream: TokenStream,
        scope_id: usize,
        scan: &mut FileScan,
    ) {
        let trees: Vec<TokenTree> = stream.into_iter().collect();
        let mut i = 0usize;
        while i < trees.len() {
            // `use ...;`
            if is_ident(&trees[i], "use") {
                let line = trees[i].span().start().line;
                let mut end = i + 1;
                while end < trees.len() && !is_punct(&trees[end], ';') {
                    end += 1;
                }
                let slice_end = (end + 1).min(trees.len());
                let stmt_stream: TokenStream = trees[i..slice_end].iter().cloned().collect();
                let parsed = parse_rust_source(&stmt_stream.to_string(), file);
                if !parsed.errors.is_empty() {
                    self.report(file, line, "cannot analyze use statement");
                }
                for imp in parsed.imports {
                    self.scopes[scope_id].imports.push(imp.clone());
                    scan.uses.push(RecordedUse {
                        scope_id,
                        imp,
                        line,
                    });
                }
                i = slice_end;
                continue;
            }

            // `extern crate self as <alias>;`
            if i + 4 < trees.len()
                && is_ident(&trees[i], "extern")
                && is_ident(&trees[i + 1], "crate")
                && is_ident(&trees[i + 2], "self")
                && is_ident(&trees[i + 3], "as")
            {
                if let TokenTree::Ident(alias_ident) = &trees[i + 4] {
                    let alias = alias_ident.to_string();
                    let line = trees[i].span().start().line;
                    self.scopes[scope_id].imports.push(ImportDecl {
                        path: vec!["crate".to_string()],
                        alias: Some(alias.clone()),
                        glob: false,
                        is_self: false,
                        visibility: String::new(),
                        line,
                        cfg: None,
                        local: true,
                        kind: "internal".into(),
                        target: CRATE.into(),
                    });
                    if self.scopes[scope_id].module == CRATE
                        && self.scopes[scope_id].parent.is_none()
                    {
                        self.self_aliases.insert(alias);
                    }
                    i += 5;
                    continue;
                }
            }

            // `include!(...)`
            if i + 1 < trees.len() && is_ident(&trees[i], "include") && is_punct(&trees[i + 1], '!')
            {
                self.report(
                    file,
                    trees[i].span().start().line,
                    "include! source has no module owner; declare a module instead",
                );
                i += 2;
                continue;
            }

            // `mod <name> { ... }`
            if i + 2 < trees.len() && is_ident(&trees[i], "mod") {
                if let (TokenTree::Ident(mod_ident), TokenTree::Group(group)) =
                    (&trees[i + 1], &trees[i + 2])
                {
                    if group.delimiter() == Delimiter::Brace {
                        let line = trees[i].span().start().line;
                        let child_mod = format!("{}::{}", self.scopes[scope_id].module, mod_ident);
                        if !self.modules.contains_key(&child_mod) {
                            self.report(
                                file,
                                line,
                                format!("inline module missing from source graph: {child_mod}"),
                            );
                        }
                        let child_scope = self.scopes.len();
                        self.scopes.push(ScopeNode {
                            module: child_mod,
                            parent: Some(scope_id),
                            imports: Vec::new(),
                        });
                        self.scan_stream(file, group.stream(), child_scope, scan);
                        i += 3;
                        continue;
                    }
                }
            }

            // Any group: `{ ... }` introduces a child block scope; `(...)`/`[...]` share scope.
            if let TokenTree::Group(group) = &trees[i] {
                let next_scope = if group.delimiter() == Delimiter::Brace {
                    let child_scope = self.scopes.len();
                    let cur_mod = self.scopes[scope_id].module.clone();
                    self.scopes.push(ScopeNode {
                        module: cur_mod,
                        parent: Some(scope_id),
                        imports: Vec::new(),
                    });
                    child_scope
                } else {
                    scope_id
                };
                self.scan_stream(file, group.stream(), next_scope, scan);
                i += 1;
                continue;
            }

            // Qualified path: `ident :: ident (:: ident)*`
            if let TokenTree::Ident(first_ident) = &trees[i] {
                let line = first_ident.span().start().line;
                if is_double_colon(&trees, i + 1) {
                    let mut path = vec![first_ident.to_string()];
                    let mut cursor = i + 1;
                    while is_double_colon(&trees, cursor) {
                        if let Some(TokenTree::Ident(next_ident)) = trees.get(cursor + 2) {
                            path.push(next_ident.to_string());
                            cursor += 3;
                        } else {
                            break;
                        }
                    }
                    if path.len() >= 2 {
                        scan.paths.push(RecordedPath {
                            scope_id,
                            path,
                            line,
                        });
                        i = cursor;
                        continue;
                    }
                }
            }

            i += 1;
        }
    }

    fn run(mut self) -> Result<Vec<CoreLayerFinding>, RepoToolError> {
        let actual: BTreeSet<String> = self
            .modules
            .get(CRATE)
            .map(|m| m.mods.iter().map(|d| d.name.clone()).collect())
            .unwrap_or_default();
        let expected: BTreeSet<String> = known_layers().into_iter().map(String::from).collect();
        if actual != expected {
            self.report(
                "src/lib.rs",
                1,
                "core layer inventory changed; review LAYERS explicitly",
            );
        }

        let files: BTreeSet<String> = self.modules.values().map(|m| m.file.clone()).collect();
        let graph_errors = self.graph.errors.clone();
        for problem in graph_errors {
            if files.contains(&problem.file) {
                self.report(
                    problem.file,
                    problem.line,
                    format!("incomplete Rust source graph: {}", problem.message),
                );
            }
        }
        let missing = self.graph.missing_modules.clone();
        for problem in missing {
            if self.modules.contains_key(&problem.module) {
                self.report(
                    problem.file,
                    problem.line,
                    format!("missing core module: {}", problem.name),
                );
            }
        }
        let orphans = self.graph.orphans.clone();
        for file in orphans {
            if file.starts_with("src/") {
                self.report(file, 1, "core source file is outside the module graph");
            }
        }

        let module_list: Vec<(String, ModuleInfo)> = self
            .modules
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (module, m) in &module_list {
            let mut seen_decls = BTreeSet::new();
            for decl in &m.mods {
                if !seen_decls.insert(decl.name.as_str()) {
                    self.report(
                        &m.file,
                        1,
                        format!("ambiguous repeated module declaration: {module}"),
                    );
                    break;
                }
            }
            if module != CRATE && owner(module).and_then(allowed_layers).is_none() {
                self.report(&m.file, 1, format!("unknown core layer: {module}"));
                continue;
            }
            if let Some((parent, _)) = module.rsplit_once("::") {
                if self.modules.get(parent).is_some_and(|pm| pm.file == m.file) {
                    continue;
                }
            }
            self.scan_file(&m.file, module)?;
        }

        if self.scans.is_empty() {
            return Err(RepoToolError::Violation(format!(
                "vacuous scan: 0 forge-core files scanned under {}",
                self.crate_dir.display()
            )));
        }

        let scans = std::mem::take(&mut self.scans);
        for scan in scans {
            for rec in scan.uses {
                let module = self.scopes[rec.scope_id].module.clone();
                self.check_edge(
                    &module,
                    &rec.imp.path,
                    rec.scope_id,
                    &scan.file,
                    rec.line,
                    rec.imp.glob,
                );
            }
            for rec in scan.paths {
                let module = self.scopes[rec.scope_id].module.clone();
                self.check_edge(
                    &module,
                    &rec.path,
                    rec.scope_id,
                    &scan.file,
                    rec.line,
                    false,
                );
            }
        }

        Ok(self.findings.into_iter().collect())
    }
}

fn is_ident(tt: &TokenTree, expected: &str) -> bool {
    matches!(tt, TokenTree::Ident(id) if id == expected)
}

fn is_punct(tt: &TokenTree, ch: char) -> bool {
    matches!(tt, TokenTree::Punct(p) if p.as_char() == ch)
}

fn is_double_colon(trees: &[TokenTree], idx: usize) -> bool {
    if idx + 1 >= trees.len() {
        return false;
    }
    matches!(
        (&trees[idx], &trees[idx + 1]),
        (TokenTree::Punct(a), TokenTree::Punct(b))
            if a.as_char() == ':' && a.spacing() == Spacing::Joint && b.as_char() == ':'
    )
}

/// Check `forge-core`'s internal module DAG through the filesystem `IoClient` port.
///
/// Accepts either `src/rust/forge-core` directly or `src/rust` (resolving `forge-core` beneath it).
pub fn check_core_layers<F>(fs: &F, root: &Path) -> Result<Vec<CoreLayerFinding>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let crate_dir = if root.file_name().and_then(|n| n.to_str()) == Some("forge-core") {
        root.to_path_buf()
    } else {
        root.join("forge-core")
    };
    LayersChecker::new(fs, &crate_dir)?.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::MemoryRepoFs;

    #[test]
    fn empty_core_dir_fails_as_vacuous_scan() {
        let fs = MemoryRepoFs::new();
        let err = check_core_layers(&fs, Path::new("/empty")).unwrap_err();
        assert!(err.to_string().contains("vacuous scan"), "got: {err}");
    }
}
