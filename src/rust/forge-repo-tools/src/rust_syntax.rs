//! `syn`-based Rust workspace parser and module/import/item graph builder
//! (replaces the pure-Python `rust_ast.py`).

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use forge_core::io_client::IoClient;
use quote::ToTokens;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, Item, UseTree, Visibility};

pub const STD_ROOTS: [&str; 3] = ["std", "core", "alloc"];
const SKIP_DIRS: [&str; 4] = ["target", ".git", "node_modules", "__pycache__"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportDecl {
    pub path: Vec<String>,
    pub alias: Option<String>,
    pub glob: bool,
    pub is_self: bool,
    pub visibility: String,
    pub line: usize,
    pub cfg: Option<String>,
    pub local: bool,
    pub kind: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ItemDecl {
    pub kind: String,
    pub name: String,
    pub visibility: String,
    pub line: usize,
    pub end_line: usize,
    pub cfg: Option<String>,
    pub macro_export: bool,
    pub proc_macro: bool,
    pub in_inline_mod: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImplMethodDecl {
    pub name: String,
    pub visibility: String,
    pub line: usize,
    pub end_line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImplDecl {
    pub target: String,
    pub trait_name: Option<String>,
    pub line: usize,
    pub end_line: usize,
    pub methods: Vec<ImplMethodDecl>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModDeclInfo {
    pub name: String,
    pub declared: String,
    pub visibility: String,
    pub line: usize,
    pub cfg: Option<String>,
    pub path_override: Option<String>,
    pub inline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MacroCallInfo {
    pub name: String,
    pub first_ident: Option<String>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ParseErrorInfo {
    pub file: String,
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MissingModuleInfo {
    pub module: String,
    pub name: String,
    pub file: String,
    pub line: usize,
    pub cfg: Option<String>,
}

/// Parsed single-file AST summary.
#[derive(Clone, Debug, Default)]
pub struct ParsedFile {
    pub file: String,
    pub line_count: usize,
    pub items: Vec<ItemDecl>,
    pub impls: Vec<ImplDecl>,
    pub imports: Vec<ImportDecl>,
    pub mods: Vec<ModDeclInfo>,
    pub macros: Vec<MacroCallInfo>,
    pub includes: Vec<String>,
    pub inline_modules: Vec<InlineModuleParsed>,
    pub errors: Vec<ParseErrorInfo>,
}

/// Nested inline `mod foo { ... }` extracted recursively during single-file parse.
#[derive(Clone, Debug)]
pub struct InlineModuleParsed {
    pub name: String,
    pub visibility: String,
    pub line: usize,
    pub end_line: usize,
    pub cfg: Option<String>,
    pub path_override: Option<String>,
    pub body: ParsedFile,
}

/// Resolved module node in the workspace graph.
#[derive(Clone, Debug, Serialize)]
pub struct ModuleInfo {
    pub path: String,
    pub crate_name: String,
    pub root: String,
    pub file: String,
    pub line_count: usize,
    pub items: Vec<ItemDecl>,
    pub impls: Vec<ImplDecl>,
    pub imports: Vec<ImportDecl>,
    pub mods: Vec<ModDeclInfo>,
    pub macros: Vec<MacroCallInfo>,
}

/// Complete workspace Rust module graph.
#[derive(Clone, Debug, Default, Serialize)]
pub struct WorkspaceGraph {
    pub crates: Vec<String>,
    pub modules: BTreeMap<String, ModuleInfo>,
    pub file_lines: BTreeMap<String, usize>,
    pub missing_modules: Vec<MissingModuleInfo>,
    pub orphans: Vec<String>,
    pub errors: Vec<ParseErrorInfo>,
}

fn vis_string(vis: &Visibility) -> String {
    match vis {
        Visibility::Public(_) => "pub".to_string(),
        Visibility::Inherited => String::new(),
        Visibility::Restricted(r) => {
            let path_str = r
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
                .join("::");
            if path_str == "crate" {
                "pub(crate)".to_string()
            } else if path_str == "super" {
                "pub(super)".to_string()
            } else if path_str == "self" {
                "pub(self)".to_string()
            } else {
                format!("pub(in {path_str})")
            }
        }
    }
}

fn extract_cfg(attrs: &[Attribute]) -> Option<String> {
    let mut cfgs = Vec::new();
    for attr in attrs {
        if attr.path().is_ident("cfg") {
            if let Ok(list) = attr.meta.require_list() {
                cfgs.push(list.tokens.to_string());
            }
        }
    }
    if cfgs.is_empty() {
        None
    } else {
        Some(cfgs.join(" && "))
    }
}

fn has_attr(attrs: &[Attribute], ident: &str) -> bool {
    attrs.iter().any(|a| a.path().is_ident(ident))
}

fn extract_path_attr(attrs: &[Attribute]) -> Option<String> {
    for attr in attrs {
        if attr.path().is_ident("path") {
            if let Ok(nv) = attr.meta.require_name_value() {
                if let syn::Expr::Lit(expr_lit) = &nv.value {
                    if let syn::Lit::Str(s) = &expr_lit.lit {
                        return Some(s.value());
                    }
                }
            }
        }
    }
    None
}

fn flatten_use_tree(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    vis: &str,
    line: usize,
    cfg: &Option<String>,
    local: bool,
    out: &mut Vec<ImportDecl>,
) {
    match tree {
        UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            flatten_use_tree(&p.tree, prefix, vis, line, cfg, local, out);
            prefix.pop();
        }
        UseTree::Name(n) => {
            let name = n.ident.to_string();
            let mut path = prefix.clone();
            let is_self = name == "self";
            path.push(name);
            out.push(ImportDecl {
                path,
                alias: None,
                glob: false,
                is_self,
                visibility: vis.to_string(),
                line,
                cfg: cfg.clone(),
                local,
                kind: String::new(),
                target: String::new(),
            });
        }
        UseTree::Rename(r) => {
            let name = r.ident.to_string();
            let alias = r.rename.to_string();
            if alias == "_" {
                return;
            }
            let mut path = prefix.clone();
            let is_self = name == "self";
            path.push(name);
            out.push(ImportDecl {
                path,
                alias: Some(alias),
                glob: false,
                is_self,
                visibility: vis.to_string(),
                line,
                cfg: cfg.clone(),
                local,
                kind: String::new(),
                target: String::new(),
            });
        }
        UseTree::Glob(_) => {
            let mut path = prefix.clone();
            path.push("*".to_string());
            out.push(ImportDecl {
                path,
                alias: None,
                glob: true,
                is_self: false,
                visibility: vis.to_string(),
                line,
                cfg: cfg.clone(),
                local,
                kind: String::new(),
                target: String::new(),
            });
        }
        UseTree::Group(g) => {
            for item in &g.items {
                flatten_use_tree(item, prefix, vis, line, cfg, local, out);
            }
        }
    }
}

struct LocalUseCollector<'a> {
    out: &'a mut Vec<ImportDecl>,
    includes: &'a mut Vec<String>,
}

impl<'ast> Visit<'ast> for LocalUseCollector<'_> {
    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        let mut prefix = Vec::new();
        if node.leading_colon.is_some() {
            prefix.push(String::new());
        }
        let line = node.span().start().line;
        let cfg = extract_cfg(&node.attrs);
        let vis = vis_string(&node.vis);
        flatten_use_tree(&node.tree, &mut prefix, &vis, line, &cfg, true, self.out);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac.path.is_ident("include") {
            if let Ok(lit) = syn::parse2::<syn::LitStr>(mac.tokens.clone()) {
                self.includes.push(lit.value());
            }
        }
    }

    fn visit_item_mod(&mut self, _node: &'ast syn::ItemMod) {
        // Inline modules are parsed as their own module scopes.
    }
}

fn first_ident_in_tokens(tokens: &proc_macro2::TokenStream) -> Option<String> {
    for tt in tokens.clone() {
        match tt {
            proc_macro2::TokenTree::Ident(id) => return Some(id.to_string()),
            proc_macro2::TokenTree::Group(g) => {
                if let Some(found) = first_ident_in_tokens(&g.stream()) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_items(items: &[Item], file: &str, in_inline_mod: bool) -> ParsedFile {
    let mut parsed = ParsedFile {
        file: file.to_string(),
        ..ParsedFile::default()
    };

    for item in items {
        match item {
            Item::Use(u) => {
                let mut prefix = Vec::new();
                if u.leading_colon.is_some() {
                    prefix.push(String::new());
                }
                let line = u.span().start().line;
                let cfg = extract_cfg(&u.attrs);
                let vis = vis_string(&u.vis);
                flatten_use_tree(
                    &u.tree,
                    &mut prefix,
                    &vis,
                    line,
                    &cfg,
                    false,
                    &mut parsed.imports,
                );
            }
            Item::Mod(m) => {
                let line = m.span().start().line;
                let vis = vis_string(&m.vis);
                let cfg = extract_cfg(&m.attrs);
                let path_override = extract_path_attr(&m.attrs);
                let name = m.ident.to_string();
                let inline = m.content.is_some();
                parsed.mods.push(ModDeclInfo {
                    name: name.clone(),
                    declared: String::new(),
                    visibility: vis.clone(),
                    line,
                    cfg: cfg.clone(),
                    path_override: path_override.clone(),
                    inline,
                });
                if let Some((_, sub_items)) = &m.content {
                    let body = parse_items(sub_items, file, true);
                    parsed.inline_modules.push(InlineModuleParsed {
                        name,
                        visibility: vis,
                        line,
                        end_line: m.span().end().line,
                        cfg,
                        path_override,
                        body,
                    });
                }
            }
            Item::Fn(f) => {
                let sp = f.span();
                parsed.items.push(ItemDecl {
                    kind: "fn".into(),
                    name: f.sig.ident.to_string(),
                    visibility: vis_string(&f.vis),
                    line: sp.start().line,
                    end_line: sp.end().line,
                    cfg: extract_cfg(&f.attrs),
                    macro_export: false,
                    proc_macro: has_attr(&f.attrs, "proc_macro")
                        || has_attr(&f.attrs, "proc_macro_derive")
                        || has_attr(&f.attrs, "proc_macro_attribute"),
                    in_inline_mod,
                });
                let mut collector = LocalUseCollector {
                    out: &mut parsed.imports,
                    includes: &mut parsed.includes,
                };
                collector.visit_block(&f.block);
            }
            Item::Struct(s) => {
                let sp = s.span();
                parsed.items.push(ItemDecl {
                    kind: "struct".into(),
                    name: s.ident.to_string(),
                    visibility: vis_string(&s.vis),
                    line: sp.start().line,
                    end_line: sp.end().line,
                    cfg: extract_cfg(&s.attrs),
                    macro_export: false,
                    proc_macro: false,
                    in_inline_mod,
                });
            }
            Item::Enum(e) => {
                let sp = e.span();
                parsed.items.push(ItemDecl {
                    kind: "enum".into(),
                    name: e.ident.to_string(),
                    visibility: vis_string(&e.vis),
                    line: sp.start().line,
                    end_line: sp.end().line,
                    cfg: extract_cfg(&e.attrs),
                    macro_export: false,
                    proc_macro: false,
                    in_inline_mod,
                });
            }
            Item::Trait(t) => {
                let sp = t.span();
                parsed.items.push(ItemDecl {
                    kind: "trait".into(),
                    name: t.ident.to_string(),
                    visibility: vis_string(&t.vis),
                    line: sp.start().line,
                    end_line: sp.end().line,
                    cfg: extract_cfg(&t.attrs),
                    macro_export: false,
                    proc_macro: false,
                    in_inline_mod,
                });
            }
            Item::Type(t) => {
                let sp = t.span();
                parsed.items.push(ItemDecl {
                    kind: "type".into(),
                    name: t.ident.to_string(),
                    visibility: vis_string(&t.vis),
                    line: sp.start().line,
                    end_line: sp.end().line,
                    cfg: extract_cfg(&t.attrs),
                    macro_export: false,
                    proc_macro: false,
                    in_inline_mod,
                });
            }
            Item::Union(u) => {
                let sp = u.span();
                parsed.items.push(ItemDecl {
                    kind: "union".into(),
                    name: u.ident.to_string(),
                    visibility: vis_string(&u.vis),
                    line: sp.start().line,
                    end_line: sp.end().line,
                    cfg: extract_cfg(&u.attrs),
                    macro_export: false,
                    proc_macro: false,
                    in_inline_mod,
                });
            }
            Item::Const(c) => {
                let sp = c.span();
                let name = c.ident.to_string();
                if name != "_" {
                    parsed.items.push(ItemDecl {
                        kind: "const".into(),
                        name,
                        visibility: vis_string(&c.vis),
                        line: sp.start().line,
                        end_line: sp.end().line,
                        cfg: extract_cfg(&c.attrs),
                        macro_export: false,
                        proc_macro: false,
                        in_inline_mod,
                    });
                }
                let mut collector = LocalUseCollector {
                    out: &mut parsed.imports,
                    includes: &mut parsed.includes,
                };
                collector.visit_expr(&c.expr);
            }
            Item::Static(s) => {
                let sp = s.span();
                parsed.items.push(ItemDecl {
                    kind: "static".into(),
                    name: s.ident.to_string(),
                    visibility: vis_string(&s.vis),
                    line: sp.start().line,
                    end_line: sp.end().line,
                    cfg: extract_cfg(&s.attrs),
                    macro_export: false,
                    proc_macro: false,
                    in_inline_mod,
                });
                let mut collector = LocalUseCollector {
                    out: &mut parsed.imports,
                    includes: &mut parsed.includes,
                };
                collector.visit_expr(&s.expr);
            }
            Item::ExternCrate(ec) => {
                let sp = ec.span();
                let name = ec
                    .rename
                    .as_ref()
                    .map(|(_, id)| id.to_string())
                    .unwrap_or_else(|| ec.ident.to_string());
                if name != "_" {
                    parsed.items.push(ItemDecl {
                        kind: "extern_crate".into(),
                        name,
                        visibility: vis_string(&ec.vis),
                        line: sp.start().line,
                        end_line: sp.end().line,
                        cfg: extract_cfg(&ec.attrs),
                        macro_export: false,
                        proc_macro: false,
                        in_inline_mod,
                    });
                }
            }
            Item::Impl(imp) => {
                let sp = imp.span();
                let target = imp.self_ty.to_token_stream().to_string();
                let trait_name = imp
                    .trait_
                    .as_ref()
                    .map(|(_, path, _)| path.to_token_stream().to_string());
                let mut methods = Vec::new();
                let mut collector = LocalUseCollector {
                    out: &mut parsed.imports,
                    includes: &mut parsed.includes,
                };
                for ii in &imp.items {
                    collector.visit_impl_item(ii);
                    if let syn::ImplItem::Fn(func) = ii {
                        let fsp = func.span();
                        methods.push(ImplMethodDecl {
                            name: func.sig.ident.to_string(),
                            visibility: vis_string(&func.vis),
                            line: fsp.start().line,
                            end_line: fsp.end().line,
                        });
                    }
                }
                parsed.impls.push(ImplDecl {
                    target,
                    trait_name,
                    line: sp.start().line,
                    end_line: sp.end().line,
                    methods,
                });
            }
            Item::Macro(m) => {
                let sp = m.span();
                let line = sp.start().line;
                if let Some(ident) = &m.ident {
                    parsed.items.push(ItemDecl {
                        kind: "macro".into(),
                        name: ident.to_string(),
                        visibility: String::new(),
                        line,
                        end_line: sp.end().line,
                        cfg: extract_cfg(&m.attrs),
                        macro_export: has_attr(&m.attrs, "macro_export"),
                        proc_macro: false,
                        in_inline_mod,
                    });
                } else {
                    let macro_name = m
                        .mac
                        .path
                        .segments
                        .last()
                        .map(|s| s.ident.to_string())
                        .unwrap_or_else(|| m.mac.path.to_token_stream().to_string());
                    if m.mac.path.is_ident("include") {
                        if let Ok(lit) = syn::parse2::<syn::LitStr>(m.mac.tokens.clone()) {
                            parsed.includes.push(lit.value());
                        }
                    }
                    let first_ident = first_ident_in_tokens(&m.mac.tokens);
                    parsed.macros.push(MacroCallInfo {
                        name: macro_name,
                        first_ident,
                        line,
                    });
                }
            }
            _ => {}
        }
    }

    parsed
}

/// Parse one Rust source file with `syn::parse_file`.
pub fn parse_rust_source(source: &str, file: &str) -> ParsedFile {
    let line_count = source.lines().count();
    match syn::parse_file(source) {
        Ok(ast) => {
            let mut parsed = parse_items(&ast.items, file, false);
            parsed.line_count = line_count;
            parsed
        }
        Err(err) => ParsedFile {
            file: file.to_string(),
            line_count,
            errors: vec![ParseErrorInfo {
                file: file.to_string(),
                line: err.span().start().line,
                message: err.to_string(),
            }],
            ..ParsedFile::default()
        },
    }
}

fn read_crate_name(manifest_text: &str) -> Option<String> {
    let mut in_package = false;
    for raw_line in manifest_text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if in_package && line.starts_with("name") {
            if let Some((_, rhs)) = line.split_once('=') {
                let trimmed = rhs.trim();
                if let Some(quoted) = trimmed.strip_prefix('"').and_then(|s| s.split('"').next()) {
                    return Some(quoted.replace('-', "_"));
                }
            }
        }
    }
    None
}

fn normalize_path(path: &Path) -> PathBuf {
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
    out
}

fn module_dir_of_file(path: &Path) -> PathBuf {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if matches!(name, "lib.rs" | "main.rs" | "mod.rs") {
        parent.to_path_buf()
    } else {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        parent.join(stem)
    }
}

fn resolve_mod_file<F>(
    fs: &F,
    decl_dir: &Path,
    file_dir: &Path,
    name: &str,
    path_override: Option<&str>,
) -> Result<Option<PathBuf>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    if let Some(rel) = path_override {
        let candidate = normalize_path(&file_dir.join(rel));
        if is_file(fs, &candidate)? {
            return Ok(Some(candidate));
        }
        let with_rs = candidate.with_extension("rs");
        if is_file(fs, &with_rs)? {
            return Ok(Some(with_rs));
        }
        let as_mod = candidate.join("mod.rs");
        if is_file(fs, &as_mod)? {
            return Ok(Some(as_mod));
        }
        return Ok(None);
    }
    let direct = normalize_path(&decl_dir.join(format!("{name}.rs")));
    if is_file(fs, &direct)? {
        return Ok(Some(direct));
    }
    let nested = normalize_path(&decl_dir.join(name).join("mod.rs"));
    if is_file(fs, &nested)? {
        return Ok(Some(nested));
    }
    Ok(None)
}

/// Build the full Rust workspace module graph over an injected `RepoFsClient`.
pub fn build_workspace_graph<F>(fs: &F, rust_root: &Path) -> Result<WorkspaceGraph, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let skip: Vec<String> = SKIP_DIRS.iter().map(|s| (*s).to_string()).collect();
    let all_files = match fs.execute(RepoFsRequest::WalkFiles {
        root: rust_root.to_path_buf(),
        skip_dirs: skip,
    })? {
        RepoFsResponse::Paths(p) => p,
        _ => return Err(RepoToolError::Io("unexpected WalkFiles response".into())),
    };

    let mut crate_dirs: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut all_rs_files: BTreeSet<PathBuf> = BTreeSet::new();
    for path in &all_files {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name == "Cargo.toml" {
            let text = read_text(fs, path)?;
            if let Some(crate_name) = read_crate_name(&text) {
                if let Some(parent) = path.parent() {
                    crate_dirs.insert(crate_name, parent.to_path_buf());
                }
            }
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            all_rs_files.insert(normalize_path(path));
        }
    }

    let mut graph = WorkspaceGraph {
        crates: crate_dirs.keys().cloned().collect(),
        ..WorkspaceGraph::default()
    };
    let mut visited_files: BTreeSet<PathBuf> = BTreeSet::new();

    for (crate_name, crate_dir) in &crate_dirs {
        let mut roots: Vec<(String, PathBuf)> = Vec::new();
        let lib = crate_dir.join("src/lib.rs");
        if is_file(fs, &lib)? {
            roots.push((crate_name.clone(), lib));
        }
        let main_rs = crate_dir.join("src/main.rs");
        if is_file(fs, &main_rs)? {
            roots.push((format!("{crate_name}::bin"), main_rs));
        }
        let build_rs = crate_dir.join("build.rs");
        if is_file(fs, &build_rs)? {
            roots.push((format!("{crate_name}::build"), build_rs));
        }
        for (sub_dir, prefix) in [
            ("src/bin", "bin"),
            ("tests", "tests"),
            ("examples", "examples"),
            ("benches", "benches"),
        ] {
            let dir = crate_dir.join(sub_dir);
            if is_dir(fs, &dir)? {
                for entry in list_dir(fs, &dir)? {
                    let p = dir.join(&entry);
                    if entry.ends_with(".rs") && is_file(fs, &p)? {
                        let stem = entry.strip_suffix(".rs").unwrap_or(&entry);
                        roots.push((format!("{crate_name}::{prefix}::{stem}"), p));
                    } else if is_dir(fs, &p)? {
                        let main_in_dir = p.join("main.rs");
                        if is_file(fs, &main_in_dir)? {
                            roots.push((format!("{crate_name}::{prefix}::{entry}"), main_in_dir));
                        }
                    }
                }
            }
        }

        for (root_mod, root_file) in roots {
            visit_file_module(
                fs,
                rust_root,
                crate_name,
                &root_mod,
                &root_mod,
                &root_file,
                true,
                &mut visited_files,
                &mut graph,
            )?;
        }
    }

    // Populate import kind/target fields.
    let crate_set: BTreeSet<String> = graph.crates.iter().cloned().collect();
    let known_modules: BTreeSet<String> = graph.modules.keys().cloned().collect();
    for mod_info in graph.modules.values_mut() {
        let from_segments: Vec<&str> = mod_info.path.split("::").collect();
        let root_segments: Vec<&str> = mod_info.root.split("::").collect();
        for imp in &mut mod_info.imports {
            let (target, kind) = classify_import(
                &imp.path,
                &from_segments,
                &root_segments,
                &crate_set,
                &known_modules,
            );
            imp.target = target;
            imp.kind = kind;
        }
    }

    // Identify orphan .rs files (files not belonging to any visited module tree, excluding nested crate subtrees).
    let crate_root_dirs: Vec<&PathBuf> = crate_dirs.values().collect();
    for rs_file in &all_rs_files {
        if visited_files.contains(rs_file) {
            continue;
        }
        // Only report files inside known crate directories (matching rust_ast.py).
        let in_some_crate = crate_root_dirs.iter().any(|cd| rs_file.starts_with(cd));
        if !in_some_crate {
            continue;
        }
        let rel = rs_file
            .strip_prefix(rust_root)
            .unwrap_or(rs_file)
            .to_string_lossy()
            .replace('\\', "/");
        graph.orphans.push(rel);
    }
    graph.orphans.sort();

    Ok(graph)
}

#[allow(clippy::too_many_arguments)]
fn visit_file_module<F>(
    fs: &F,
    rust_root: &Path,
    crate_name: &str,
    root_mod: &str,
    mod_path: &str,
    file_path: &Path,
    is_crate_root: bool,
    visited_files: &mut BTreeSet<PathBuf>,
    graph: &mut WorkspaceGraph,
) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let norm = normalize_path(file_path);
    visited_files.insert(norm.clone());
    let rel_file = norm
        .strip_prefix(rust_root)
        .unwrap_or(&norm)
        .to_string_lossy()
        .replace('\\', "/");
    let source = read_text(fs, &norm)?;
    let parsed = parse_rust_source(&source, &rel_file);
    let file_dir = norm
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mod_dir = if is_crate_root {
        file_dir.clone()
    } else {
        module_dir_of_file(&norm)
    };
    insert_parsed_module(
        fs,
        rust_root,
        crate_name,
        root_mod,
        mod_path,
        &rel_file,
        &file_dir,
        &mod_dir,
        parsed,
        visited_files,
        graph,
    )
}

#[allow(clippy::too_many_arguments)]
fn insert_parsed_module<F>(
    fs: &F,
    rust_root: &Path,
    crate_name: &str,
    root_mod: &str,
    mod_path: &str,
    rel_file: &str,
    file_dir: &Path,
    mod_dir: &Path,
    mut parsed: ParsedFile,
    visited_files: &mut BTreeSet<PathBuf>,
    graph: &mut WorkspaceGraph,
) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    graph.errors.append(&mut parsed.errors);
    graph
        .file_lines
        .entry(rel_file.to_string())
        .or_insert(parsed.line_count);

    for inc in &parsed.includes {
        visited_files.insert(normalize_path(&file_dir.join(inc)));
    }

    for decl in &mut parsed.mods {
        decl.declared = format!("{mod_path}::{}", decl.name);
    }

    let mods_snapshot = parsed.mods.clone();
    let inline_mods = std::mem::take(&mut parsed.inline_modules);

    graph.modules.insert(
        mod_path.to_string(),
        ModuleInfo {
            path: mod_path.to_string(),
            crate_name: crate_name.to_string(),
            root: root_mod.to_string(),
            file: rel_file.to_string(),
            line_count: parsed.line_count,
            items: parsed.items,
            impls: parsed.impls,
            imports: parsed.imports,
            mods: parsed.mods,
            macros: parsed.macros,
        },
    );

    // Process out-of-line `mod foo;` declarations.
    for decl in &mods_snapshot {
        if decl.inline {
            continue;
        }
        let child_mod = format!("{mod_path}::{}", decl.name);
        if let Some(found_file) = resolve_mod_file(
            fs,
            mod_dir,
            file_dir,
            &decl.name,
            decl.path_override.as_deref(),
        )? {
            visit_file_module(
                fs,
                rust_root,
                crate_name,
                root_mod,
                &child_mod,
                &found_file,
                false,
                visited_files,
                graph,
            )?;
        } else {
            graph.missing_modules.push(MissingModuleInfo {
                module: mod_path.to_string(),
                name: decl.name.clone(),
                file: rel_file.to_string(),
                line: decl.line,
                cfg: decl.cfg.clone(),
            });
        }
    }

    // Process inline `mod foo { ... }` blocks.
    for inline_mod in inline_mods {
        let child_mod = format!("{mod_path}::{}", inline_mod.name);
        let child_dir = if let Some(rel) = &inline_mod.path_override {
            normalize_path(&file_dir.join(rel))
        } else {
            mod_dir.join(&inline_mod.name)
        };
        insert_parsed_module(
            fs,
            rust_root,
            crate_name,
            root_mod,
            &child_mod,
            rel_file,
            file_dir,
            &child_dir,
            inline_mod.body,
            visited_files,
            graph,
        )?;
    }

    Ok(())
}

fn walk_up(segments: &[String], modules: &BTreeSet<String>) -> String {
    for cut in (1..=segments.len()).rev() {
        let candidate = segments[..cut].join("::");
        if modules.contains(&candidate) {
            return candidate;
        }
    }
    segments.join("::")
}

fn classify_import(
    path: &[String],
    from_module: &[&str],
    root_module: &[&str],
    crates: &BTreeSet<String>,
    modules: &BTreeSet<String>,
) -> (String, String) {
    if path.is_empty() {
        return (String::new(), "external".into());
    }
    let head = path[0].as_str();
    if STD_ROOTS.contains(&head) {
        return (path.join("::"), "std".into());
    }
    if head == "crate" || head.is_empty() {
        let mut full: Vec<String> = root_module.iter().map(|s| (*s).to_string()).collect();
        full.extend(
            path[1..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&full, modules), "internal".into());
    }
    if head == "self" {
        let mut full: Vec<String> = from_module.iter().map(|s| (*s).to_string()).collect();
        full.extend(
            path[1..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&full, modules), "internal".into());
    }
    if head == "super" {
        let ups = path.iter().take_while(|s| s.as_str() == "super").count();
        let keep = from_module.len().saturating_sub(ups);
        let mut full: Vec<String> = from_module[..keep]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        full.extend(
            path[ups..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&full, modules), "internal".into());
    }
    let norm_head = head.replace('-', "_");
    if crates.contains(&norm_head) {
        let mut full = vec![norm_head];
        full.extend(
            path[1..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&full, modules), "crate".into());
    }
    let mut sub_candidate: Vec<String> = from_module.iter().map(|s| (*s).to_string()).collect();
    sub_candidate.push(head.to_string());
    if modules.contains(&sub_candidate.join("::")) {
        sub_candidate.extend(
            path[1..]
                .iter()
                .filter(|s| *s != "*" && *s != "self")
                .cloned(),
        );
        return (walk_up(&sub_candidate, modules), "internal".into());
    }
    (path.join("::"), "external".into())
}

fn read_text<F>(fs: &F, path: &Path) -> Result<String, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ReadBytes(path.to_path_buf()))? {
        RepoFsResponse::Bytes(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
        _ => Err(RepoToolError::Io("unexpected ReadBytes response".into())),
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

fn is_dir<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsDir(path.to_path_buf()))? {
        RepoFsResponse::Bool(v) => Ok(v),
        _ => Err(RepoToolError::Io("unexpected IsDir response".into())),
    }
}

fn list_dir<F>(fs: &F, path: &Path) -> Result<Vec<String>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ListDir(path.to_path_buf()))? {
        RepoFsResponse::Entries(e) => Ok(e),
        _ => Err(RepoToolError::Io("unexpected ListDir response".into())),
    }
}

#[cfg(test)]
#[path = "rust_syntax_test.rs"]
mod tests;
