//! Read-only guard preventing unapproved raw subprocess spawns outside
//! `UNIVERSAL_ADAPTERS`, `STREAMING_EXCEPTIONS`, and explicitly tracked
//! `LEGACY_DEBT` (port of `check_process_exec.py`, evolved for `forge-process`).

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use crate::rust_syntax::{build_workspace_graph, WorkspaceGraph};
use forge_core::io_client::IoClient;
use proc_macro2::{TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, ImplItem, Item, TraitItem, UseTree};

/// One allowlisted subprocess spawn site: `(path relative to src/rust, max_count, reason)`.
pub type ProcessSiteEntry = (&'static str, usize, &'static str);

forge_macros::render_template!(
    "authoring/forge-repo-tools/resources/process_exec_policy.yaml",
    "authoring/forge-repo-tools/templates/guard_tables.tmpl",
    "authoring/forge-repo-tools/resources/guard_tables.schema.yaml",
);

/// Result of running the process-exec guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessExecReport {
    pub files_scanned: usize,
    pub seen: BTreeMap<String, usize>,
    pub errors: Vec<String>,
}

impl ProcessExecReport {
    pub fn total_sites(&self) -> usize {
        self.seen.values().sum()
    }
}

#[derive(Clone, Debug, Default)]
struct AliasScope {
    cmd_types: BTreeSet<String>,
    cmd_new_fns: BTreeSet<String>,
    unistd_mods: BTreeSet<String>,
    libc_mods: BTreeSet<String>,
    alt_fns: BTreeSet<String>,
}

impl AliasScope {
    fn record_use_tree(&mut self, prefix: &mut Vec<String>, tree: &UseTree) {
        match tree {
            UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                self.record_use_tree(prefix, &p.tree);
                prefix.pop();
            }
            UseTree::Name(n) => {
                let mut full = prefix.clone();
                full.push(n.ident.to_string());
                self.classify_import(&full, &n.ident.to_string());
            }
            UseTree::Rename(r) => {
                let mut full = prefix.clone();
                full.push(r.ident.to_string());
                self.classify_import(&full, &r.rename.to_string());
            }
            UseTree::Glob(_) => {
                let joined: Vec<&str> = prefix.iter().map(String::as_str).collect();
                if matches!(joined.as_slice(), [.., "process"]) {
                    self.cmd_types.insert("Command".to_string());
                } else if matches!(joined.as_slice(), [.., "nix", "unistd"]) {
                    for fn_name in ["fork", "execv", "execve", "execvp", "execvpe", "fexecve"] {
                        self.alt_fns.insert(fn_name.to_string());
                    }
                } else if matches!(joined.as_slice(), [.., "libc"]) {
                    for fn_name in ["posix_spawn", "posix_spawnp"] {
                        self.alt_fns.insert(fn_name.to_string());
                    }
                }
            }
            UseTree::Group(g) => {
                for item in &g.items {
                    self.record_use_tree(prefix, item);
                }
            }
        }
    }

    fn classify_import(&mut self, full: &[String], local: &str) {
        let segs: Vec<&str> = full.iter().map(String::as_str).collect();
        if matches!(segs.as_slice(), [.., "Command"]) {
            self.cmd_types.insert(local.to_string());
        } else if matches!(segs.as_slice(), [.., "Command", "new"]) {
            self.cmd_new_fns.insert(local.to_string());
        } else if matches!(segs.as_slice(), [.., "nix", "unistd"]) {
            self.unistd_mods.insert(local.to_string());
        } else if matches!(
            segs.as_slice(),
            [
                ..,
                "nix",
                "unistd",
                "fork" | "execv" | "execve" | "execvp" | "execvpe" | "fexecve"
            ]
        ) {
            self.alt_fns.insert(local.to_string());
        } else if matches!(segs.as_slice(), [.., "libc"]) {
            self.libc_mods.insert(local.to_string());
        } else if matches!(
            segs.as_slice(),
            [.., "libc", "posix_spawn" | "posix_spawnp"]
        ) {
            self.alt_fns.insert(local.to_string());
        }
    }

    fn matches_path(&self, segs: &[String]) -> bool {
        let s: Vec<&str> = segs.iter().map(String::as_str).collect();
        if s.len() == 1 {
            return self.cmd_new_fns.contains(s[0]) || self.alt_fns.contains(s[0]);
        }
        let last = s[s.len() - 1];
        let prev = s[s.len() - 2];
        if last == "new" && (prev == "Command" || self.cmd_types.contains(prev)) {
            return true;
        }
        if matches!(
            s.as_slice(),
            [
                ..,
                "nix",
                "unistd",
                "fork" | "execv" | "execve" | "execvp" | "execvpe" | "fexecve"
            ] | [.., "libc", "posix_spawn" | "posix_spawnp"]
        ) {
            return true;
        }
        if s.len() == 2 {
            if self.unistd_mods.contains(prev)
                && matches!(
                    last,
                    "fork" | "execv" | "execve" | "execvp" | "execvpe" | "fexecve"
                )
            {
                return true;
            }
            if self.libc_mods.contains(prev) && matches!(last, "posix_spawn" | "posix_spawnp") {
                return true;
            }
        }
        false
    }
}

fn attrs_have_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr
                .meta
                .require_list()
                .ok()
                .is_some_and(|list| is_strictly_cfg_test(&list.tokens.to_string()))
    })
}

fn item_attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

fn impl_item_attrs(item: &ImplItem) -> &[Attribute] {
    match item {
        ImplItem::Const(i) => &i.attrs,
        ImplItem::Fn(i) => &i.attrs,
        ImplItem::Type(i) => &i.attrs,
        ImplItem::Macro(i) => &i.attrs,
        _ => &[],
    }
}

fn trait_item_attrs(item: &TraitItem) -> &[Attribute] {
    match item {
        TraitItem::Const(i) => &i.attrs,
        TraitItem::Fn(i) => &i.attrs,
        TraitItem::Type(i) => &i.attrs,
        TraitItem::Macro(i) => &i.attrs,
        _ => &[],
    }
}

fn expr_attrs(expr: &Expr) -> &[Attribute] {
    match expr {
        Expr::Array(e) => &e.attrs,
        Expr::Assign(e) => &e.attrs,
        Expr::Async(e) => &e.attrs,
        Expr::Await(e) => &e.attrs,
        Expr::Binary(e) => &e.attrs,
        Expr::Block(e) => &e.attrs,
        Expr::Break(e) => &e.attrs,
        Expr::Call(e) => &e.attrs,
        Expr::Cast(e) => &e.attrs,
        Expr::Closure(e) => &e.attrs,
        Expr::Const(e) => &e.attrs,
        Expr::Continue(e) => &e.attrs,
        Expr::Field(e) => &e.attrs,
        Expr::ForLoop(e) => &e.attrs,
        Expr::Group(e) => &e.attrs,
        Expr::If(e) => &e.attrs,
        Expr::Index(e) => &e.attrs,
        Expr::Let(e) => &e.attrs,
        Expr::Lit(e) => &e.attrs,
        Expr::Loop(e) => &e.attrs,
        Expr::Macro(e) => &e.attrs,
        Expr::Match(e) => &e.attrs,
        Expr::MethodCall(e) => &e.attrs,
        Expr::Paren(e) => &e.attrs,
        Expr::Path(e) => &e.attrs,
        Expr::Range(e) => &e.attrs,
        Expr::Reference(e) => &e.attrs,
        Expr::Repeat(e) => &e.attrs,
        Expr::Return(e) => &e.attrs,
        Expr::Struct(e) => &e.attrs,
        Expr::Try(e) => &e.attrs,
        Expr::TryBlock(e) => &e.attrs,
        Expr::Tuple(e) => &e.attrs,
        Expr::Unary(e) => &e.attrs,
        Expr::Unsafe(e) => &e.attrs,
        Expr::While(e) => &e.attrs,
        Expr::Yield(e) => &e.attrs,
        _ => &[],
    }
}

struct SpawnVisitor {
    scopes: Vec<AliasScope>,
    count: usize,
}

impl SpawnVisitor {
    fn new() -> Self {
        Self {
            scopes: vec![AliasScope::default()],
            count: 0,
        }
    }

    fn current_scope(&self) -> &AliasScope {
        self.scopes.last().expect("at least root scope exists")
    }

    fn collect_uses_in_items<'ast>(&mut self, items: impl Iterator<Item = &'ast Item>) {
        let mut scope = self.current_scope().clone();
        for item in items {
            if let Item::Use(u) = item {
                if !attrs_have_cfg_test(&u.attrs) {
                    let mut prefix = Vec::new();
                    scope.record_use_tree(&mut prefix, &u.tree);
                }
            }
        }
        self.scopes.push(scope);
    }

    fn scan_macro_tokens(&mut self, tokens: TokenStream) {
        let list: Vec<TokenTree> = tokens.into_iter().collect();
        let mut idx = 0usize;
        while idx < list.len() {
            match &list[idx] {
                TokenTree::Group(g) => {
                    self.scan_macro_tokens(g.stream());
                    idx += 1;
                }
                TokenTree::Ident(first) => {
                    let mut segs = vec![first.to_string()];
                    let mut cur = idx + 1;
                    while cur + 2 < list.len() {
                        if let (
                            TokenTree::Punct(p1),
                            TokenTree::Punct(p2),
                            TokenTree::Ident(next_id),
                        ) = (&list[cur], &list[cur + 1], &list[cur + 2])
                        {
                            if p1.as_char() == ':' && p2.as_char() == ':' {
                                segs.push(next_id.to_string());
                                cur += 3;
                                continue;
                            }
                        }
                        break;
                    }
                    if self.current_scope().matches_path(&segs) {
                        self.count += 1;
                    }
                    idx = cur;
                }
                _ => idx += 1,
            }
        }
    }
}

impl<'ast> Visit<'ast> for SpawnVisitor {
    fn visit_file(&mut self, file: &'ast syn::File) {
        self.collect_uses_in_items(file.items.iter());
        visit::visit_file(self, file);
        self.scopes.pop();
    }

    fn visit_item(&mut self, item: &'ast Item) {
        if attrs_have_cfg_test(item_attrs(item)) {
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if attrs_have_cfg_test(&node.attrs) {
            return;
        }
        if let Some((_, items)) = &node.content {
            self.collect_uses_in_items(items.iter());
            visit::visit_item_mod(self, node);
            self.scopes.pop();
        } else {
            visit::visit_item_mod(self, node);
        }
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        let mut scope = self.current_scope().clone();
        for stmt in &block.stmts {
            if let syn::Stmt::Item(Item::Use(u)) = stmt {
                if !attrs_have_cfg_test(&u.attrs) {
                    let mut prefix = Vec::new();
                    scope.record_use_tree(&mut prefix, &u.tree);
                }
            }
        }
        self.scopes.push(scope);
        visit::visit_block(self, block);
        self.scopes.pop();
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if attrs_have_cfg_test(impl_item_attrs(item)) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        if attrs_have_cfg_test(trait_item_attrs(item)) {
            return;
        }
        visit::visit_trait_item(self, item);
    }

    fn visit_stmt(&mut self, stmt: &'ast syn::Stmt) {
        let skip = match stmt {
            syn::Stmt::Local(l) => attrs_have_cfg_test(&l.attrs),
            syn::Stmt::Item(i) => attrs_have_cfg_test(item_attrs(i)),
            syn::Stmt::Expr(e, _) => attrs_have_cfg_test(expr_attrs(e)),
            syn::Stmt::Macro(m) => attrs_have_cfg_test(&m.attrs),
        };
        if skip {
            return;
        }
        visit::visit_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if attrs_have_cfg_test(expr_attrs(expr)) {
            return;
        }
        visit::visit_expr(self, expr);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        let segs: Vec<String> = node
            .path
            .segments
            .iter()
            .map(|seg| seg.ident.to_string())
            .collect();
        if self.current_scope().matches_path(&segs) {
            self.count += 1;
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.scan_macro_tokens(mac.tokens.clone());
        visit::visit_macro(self, mac);
    }
}

/// Count unexempted raw subprocess spawns in production Rust items using `syn` AST inspection.
/// Fails closed on syntax errors rather than silently skipping unparseable files.
pub fn count_raw_spawns_ast(text: &str) -> Result<usize, String> {
    let syntax = syn::parse_file(text).map_err(|err| err.to_string())?;
    let mut visitor = SpawnVisitor::new();
    visitor.visit_file(&syntax);
    Ok(visitor.count)
}

fn is_guarded_rust_file(package_relative: &Path) -> bool {
    if package_relative.extension().and_then(|ext| ext.to_str()) != Some("rs") {
        return false;
    }
    if package_relative == Path::new("build.rs") {
        return true;
    }
    for part in package_relative.iter().filter_map(|s| s.to_str()) {
        match part {
            "src" | "examples" => return true,
            "tests" | "benches" | "fixtures" => return false,
            _ => {}
        }
    }
    false
}

pub(crate) fn is_strictly_cfg_test(cfg: &str) -> bool {
    cfg.split(" && ").any(|clause| {
        let compact: String = clause
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        if compact == "test" {
            return true;
        }
        let Some(inner) = compact
            .strip_prefix("all(")
            .and_then(|s| s.strip_suffix(')'))
        else {
            return false;
        };
        let mut depth = 0usize;
        let mut start = 0usize;
        for (idx, ch) in inner.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    if &inner[start..idx] == "test" {
                        return true;
                    }
                    start = idx + 1;
                }
                _ => {}
            }
        }
        &inner[start..] == "test"
    })
}

fn module_is_cfg_test(mod_path: &str, mod_decl_cfg: &BTreeMap<String, Option<String>>) -> bool {
    let segments: Vec<&str> = mod_path.split("::").collect();
    for cut in 2..=segments.len() {
        let prefix = segments[..cut].join("::");
        if let Some(Some(cfg)) = mod_decl_cfg.get(&prefix) {
            if is_strictly_cfg_test(cfg) {
                return true;
            }
        }
    }
    false
}

fn test_only_by_file(graph: &WorkspaceGraph) -> BTreeMap<String, bool> {
    let mut mod_decl_cfg: BTreeMap<String, Option<String>> = BTreeMap::new();
    for m in graph.modules.values() {
        for decl in &m.mods {
            mod_decl_cfg.insert(decl.declared.clone(), decl.cfg.clone());
        }
    }

    let mut file_status: BTreeMap<String, bool> = BTreeMap::new();
    for (mod_path, m) in &graph.modules {
        let test_only = matches!(m.root.split("::").nth(1), Some("tests" | "benches"))
            || module_is_cfg_test(mod_path, &mod_decl_cfg);
        file_status
            .entry(m.file.clone())
            .and_modify(|all_test| *all_test = *all_test && test_only)
            .or_insert(test_only);
    }

    file_status
}

/// Scan Forge package sources, examples, binaries, and build scripts at any
/// compartment depth and enforce the per-file process policy.
pub fn check_process_exec<F>(fs: &F, rust_root: &Path) -> Result<ProcessExecReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let graph = build_workspace_graph(fs, rust_root)?;
    let test_only = test_only_by_file(&graph);
    let mut allowed: BTreeMap<&str, usize> = BTreeMap::new();
    for table in [UNIVERSAL_ADAPTERS, STREAMING_EXCEPTIONS, LEGACY_DEBT] {
        for &(path, max_count, _) in table {
            allowed.insert(path, max_count);
        }
    }

    let paths = match fs.execute(RepoFsRequest::WalkFiles {
        root: rust_root.to_path_buf(),
        skip_dirs: vec!["target".into(), ".git".into(), "node_modules".into()],
    })? {
        RepoFsResponse::Paths(p) => p,
        _ => return Err(RepoToolError::Io("unexpected WalkFiles response".into())),
    };

    let mut files_scanned = 0usize;
    let mut seen = BTreeMap::new();
    let mut errors = Vec::new();
    for path in paths {
        let Ok(rel) = path.strip_prefix(rust_root) else {
            continue;
        };
        let rel_posix = rel.to_string_lossy().replace('\\', "/");
        let Some((dir, name)) = path
            .ancestors()
            .find_map(|p| graph.package_dirs.get_key_value(p))
        else {
            continue;
        };
        if !name.starts_with("forge_") {
            continue;
        }
        let classified = test_only.get(&rel_posix).copied();
        if classified != Some(false)
            && !is_guarded_rust_file(path.strip_prefix(dir).expect("ancestor"))
        {
            continue;
        }
        files_scanned += 1;
        if classified == Some(true) {
            continue;
        }

        let bytes = match fs.execute(RepoFsRequest::ReadBytes(path))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        let text = String::from_utf8_lossy(&bytes);
        let count = match count_raw_spawns_ast(&text) {
            Ok(count) => count,
            Err(err) => {
                errors.push(format!(
                    "Syntax error scanning {rel_posix} for raw subprocess spawns: {err}"
                ));
                continue;
            }
        };
        if count == 0 {
            continue;
        }
        seen.insert(rel_posix.clone(), count);
        match allowed.get(rel_posix.as_str()) {
            None => errors.push(format!(
                "Unapproved raw {} ({count}x) in {rel_posix}; route through forge-process IoClient.",
                ["Command", "::", "new"].concat()
            )),
            Some(&max_count) if count > max_count => errors.push(format!(
                "Raw {} count grew in {rel_posix} ({count} > {max_count}); route new subprocesses through forge-process IoClient.",
                ["Command", "::", "new"].concat()
            )),
            Some(_) => {}
        }
    }

    if files_scanned == 0 {
        errors.push(format!(
            "vacuous scan: 0 guarded Rust files scanned under {}",
            rust_root.display()
        ));
    }

    Ok(ProcessExecReport {
        files_scanned,
        seen,
        errors,
    })
}

#[cfg(test)]
#[path = "check_process_exec_test.rs"]
mod tests;
