//! Non-`#[cfg(test)]` Rust AST scanner discovering systemd `CREDENTIALS_DIRECTORY`
//! credential names loaded by Forge service binaries and their helper loaders.

use crate::check_reachability::ast_scan::{attrs_are_test_only, is_non_production_rust_file};
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use crate::rust_syntax::{module_dir_of_file, normalize_path, resolve_mod_file};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ExprCall, ExprLit, ExprMacro, ExprMethodCall, ImplItem, Item, ItemFn, ItemMod,
    Lit, ReturnType, TraitItem, Type,
};

/// One static credential name loaded by production Rust code from `CREDENTIALS_DIRECTORY`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct LoadedCredential {
    pub name: String,
    pub source_file: String,
    pub loader_fn: String,
    pub required: bool,
}

/// One dynamic role-scoped credential pattern (e.g. `mac-node-artifact-fetch.<role>.token`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct DynamicCredentialPattern {
    pub prefix: String,
    pub suffix: String,
    pub source_file: String,
    pub loader_fn: String,
}

impl DynamicCredentialPattern {
    pub fn matches(&self, name: &str) -> bool {
        let Some(rest) = name.strip_prefix(&self.prefix) else {
            return false;
        };
        let Some(middle) = rest.strip_suffix(&self.suffix) else {
            return false;
        };
        !middle.is_empty()
            && middle
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }
}

/// All credentials loaded by one production binary (directly and via called helper functions).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BinaryCredentialSurface {
    pub binary: String,
    pub bin_file: String,
    pub loaded: Vec<LoadedCredential>,
    pub dynamic_patterns: Vec<DynamicCredentialPattern>,
    pub(super) package_loaded: BTreeSet<String>,
    pub(super) package_patterns: BTreeSet<DynamicCredentialPattern>,
}

#[derive(Clone, Debug, Default)]
struct FnCredentialFacts {
    file: String,
    name: String,
    returns_option: bool,
    uses_credentials_dir: bool,
    direct_literals: BTreeSet<String>,
    dynamic_prefixes: BTreeSet<String>,
    dynamic_suffixes: BTreeSet<String>,
    called_fns: BTreeSet<String>,
    scoped_token_calls: Vec<String>,
    paired_hmac_calls: Vec<(String, String)>,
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

/// Discover all production binaries under `rust_root` and every credential name they load.
pub fn scan_binary_credentials<F>(
    fs: &F,
    rust_root: &Path,
) -> Result<(usize, BTreeMap<String, BinaryCredentialSurface>), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let rust_root = normalize_path(rust_root);
    let rust_root = rust_root.as_path();
    let all_paths = walk_files(fs, rust_root)?;
    let mut files_scanned = 0usize;
    let mut bin_to_file: BTreeMap<String, String> = BTreeMap::new();
    let mut lib_roots = BTreeMap::new();
    let mut module_decls = BTreeMap::new();
    let mut fns_by_file: BTreeMap<String, Vec<FnCredentialFacts>> = BTreeMap::new();
    let mut fns_by_name: BTreeMap<String, Vec<FnCredentialFacts>> = BTreeMap::new();

    // First read Cargo.toml `[[bin]]` declarations so custom bin paths are mapped accurately.
    for path in &all_paths {
        if path.file_name().and_then(|n| n.to_str()) != Some("Cargo.toml") {
            continue;
        }
        let Ok(rel_manifest) = path.strip_prefix(rust_root) else {
            continue;
        };
        let rel_str = rel_manifest.to_string_lossy().replace('\\', "/");
        if rel_str.contains("/tests/") || rel_str.starts_with("tests/") {
            continue;
        }
        let raw = read_utf8(fs, path)?;
        let Ok(doc) = toml::from_str::<toml::Value>(&raw) else {
            continue;
        };
        if doc.get("package").is_none() {
            continue;
        }
        let crate_dir = rel_manifest.parent().unwrap_or_else(|| Path::new(""));
        let lib_path = doc
            .get("lib")
            .and_then(|lib| lib.get("path"))
            .and_then(toml::Value::as_str);
        lib_roots.insert(
            crate_dir.to_path_buf(),
            normalize_path(&crate_dir.join(lib_path.unwrap_or("src/lib.rs"))),
        );
        if let Some(bins) = doc.get("bin").and_then(|b| b.as_array()) {
            for bin in bins {
                if let (Some(name), Some(p)) = (
                    bin.get("name").and_then(|n| n.as_str()),
                    bin.get("path").and_then(|p| p.as_str()),
                ) {
                    bin_to_file.insert(
                        name.to_string(),
                        path_string(&normalize_path(&crate_dir.join(p))),
                    );
                }
            }
        }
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
        // Also pick up conventional `src/bin/<name>.rs`.
        if let Some(stem) = conventional_bin_name(&rel) {
            bin_to_file.entry(stem).or_insert_with(|| rel.clone());
        }
        let raw = read_utf8(fs, path)?;
        let Ok(parsed) = syn::parse_file(&raw) else {
            continue;
        };
        files_scanned += 1;
        if attrs_are_test_only(&parsed.attrs) {
            continue;
        }
        let module_items: Vec<_> = parsed
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Mod(module) if !attrs_are_test_only(&module.attrs) => Some(module.clone()),
                _ => None,
            })
            .collect();
        if !module_items.is_empty() {
            module_decls.insert(rel.clone(), module_items);
        }
        let mut visitor = CredFileVisitor {
            file: rel.clone(),
            fns: Vec::new(),
        };
        visitor.visit_file(&parsed);
        for f in &visitor.fns {
            fns_by_name
                .entry(f.name.clone())
                .or_default()
                .push(f.clone());
        }
        fns_by_file.insert(rel, visitor.fns);
    }

    let mut surfaces = BTreeMap::new();
    for (bin_name, bin_file) in &bin_to_file {
        let mut surface = BinaryCredentialSurface {
            binary: bin_name.clone(),
            bin_file: bin_file.clone(),
            ..BinaryCredentialSurface::default()
        };
        let Some(root_fns) = fns_by_file.get(bin_file) else {
            surfaces.insert(bin_name.clone(), surface);
            continue;
        };

        // BFS from functions defined in the binary file through directly called functions.
        let mut visited_fns: BTreeSet<(String, String)> = BTreeSet::new();
        let mut queue: VecDeque<FnCredentialFacts> = VecDeque::new();
        for f in root_fns {
            if visited_fns.insert((f.file.clone(), f.name.clone())) {
                queue.push_back(f.clone());
            }
        }

        let mut loaded_map: BTreeMap<String, LoadedCredential> = BTreeMap::new();
        let mut dynamic_set: BTreeSet<DynamicCredentialPattern> = BTreeSet::new();

        let bin_file_set: BTreeSet<&str> = bin_to_file.values().map(String::as_str).collect();
        while let Some(cur) = queue.pop_front() {
            record_function_credentials(&cur, &mut loaded_map, &mut dynamic_set);

            // Follow calls to named loader functions:
            // - Generic entrypoints (`run`, `main`) only resolve within the SAME file.
            // - Named credential/token loaders never jump into a DIFFERENT binary file.
            for callee in &cur.called_fns {
                if !is_followable_callee(callee) {
                    continue;
                }
                let same_file_only = matches!(callee.as_str(), "run" | "main");
                if let Some(matches) = fns_by_name.get(callee) {
                    for target in matches {
                        if same_file_only && target.file != cur.file {
                            continue;
                        }
                        if target.file != *bin_file && bin_file_set.contains(target.file.as_str()) {
                            continue;
                        }
                        if visited_fns.insert((target.file.clone(), target.name.clone())) {
                            queue.push_back(target.clone());
                        }
                    }
                }
            }
        }

        // Package evidence answers only whether a unit's declaration is unused. A
        // shared library may serve several binaries with different required credentials.
        let mut package_loaded = BTreeMap::new();
        let bin_path = Path::new(bin_file);
        let owner = package_owner(bin_path, &lib_roots);
        let mut roots = vec![bin_path];
        if let Some(owner) = owner {
            roots.push(&lib_roots[owner]);
        }
        let mut visited = BTreeSet::new();
        let mut modules: VecDeque<_> = roots
            .into_iter()
            .map(|root| (root.to_path_buf(), true))
            .collect();
        while let Some((file, is_root)) = modules.pop_front() {
            if package_owner(&file, &lib_roots) != owner || !visited.insert(file.clone()) {
                continue;
            }
            let rel = path_string(&file);
            let Some(functions) = fns_by_file.get(&rel) else {
                continue;
            };
            for facts in functions {
                record_function_credentials(
                    facts,
                    &mut package_loaded,
                    &mut surface.package_patterns,
                );
            }
            if let Some(decls) = module_decls.get(&rel) {
                let full = rust_root.join(&file);
                let file_dir = full.parent().expect("Rust source has a parent directory");
                let module_dir = if is_root {
                    file_dir.to_path_buf()
                } else {
                    module_dir_of_file(&full)
                };
                enqueue_child_modules(fs, rust_root, decls, &module_dir, file_dir, &mut modules)?;
            }
        }
        surface.package_loaded = package_loaded.into_keys().collect();
        surface.loaded = loaded_map.into_values().collect();
        surface.dynamic_patterns = dynamic_set.into_iter().collect();
        surfaces.insert(bin_name.clone(), surface);
    }

    Ok((files_scanned, surfaces))
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn package_owner<'a>(path: &'a Path, packages: &BTreeMap<PathBuf, PathBuf>) -> Option<&'a Path> {
    path.ancestors().find(|dir| packages.contains_key(*dir))
}

fn enqueue_child_modules<F>(
    fs: &F,
    rust_root: &Path,
    decls: &[ItemMod],
    module_dir: &Path,
    path_attr_dir: &Path,
    queue: &mut VecDeque<(PathBuf, bool)>,
) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    for module in decls {
        if attrs_are_test_only(&module.attrs) {
            continue;
        }
        let name = module.ident.to_string();
        let path_override = module.attrs.iter().find_map(|attr| {
            if !attr.path().is_ident("path") {
                return None;
            }
            extract_str_literal(&attr.meta.require_name_value().ok()?.value)
        });
        if let Some((_, items)) = &module.content {
            let child_dir = match path_override {
                Some(path) => path_attr_dir.join(path),
                None => module_dir.join(name),
            };
            let children: Vec<_> = items
                .iter()
                .filter_map(|item| match item {
                    Item::Mod(module) => Some(module.clone()),
                    _ => None,
                })
                .collect();
            enqueue_child_modules(fs, rust_root, &children, &child_dir, &child_dir, queue)?;
        } else if let Some(file) = resolve_mod_file(
            fs,
            module_dir,
            path_attr_dir,
            &name,
            path_override.as_deref(),
        )? {
            if let Ok(relative) = file.strip_prefix(rust_root) {
                queue.push_back((relative.to_path_buf(), path_override.is_some()));
            }
        }
    }
    Ok(())
}

fn record_function_credentials(
    facts: &FnCredentialFacts,
    loaded: &mut BTreeMap<String, LoadedCredential>,
    patterns: &mut BTreeSet<DynamicCredentialPattern>,
) {
    let required = !facts.returns_option;
    if facts.uses_credentials_dir {
        for lit in &facts.direct_literals {
            record_loaded(loaded, lit, &facts.file, &facts.name, required);
        }
        for pfx in &facts.dynamic_prefixes {
            for sfx in &facts.dynamic_suffixes {
                patterns.insert(DynamicCredentialPattern {
                    prefix: pfx.clone(),
                    suffix: sfx.clone(),
                    source_file: facts.file.clone(),
                    loader_fn: facts.name.clone(),
                });
            }
        }
    }
    for tok in &facts.scoped_token_calls {
        record_loaded(loaded, tok, &facts.file, &facts.name, required);
    }
    for (tok, hmac) in &facts.paired_hmac_calls {
        record_loaded(loaded, tok, &facts.file, &facts.name, required);
        record_loaded(loaded, hmac, &facts.file, &facts.name, required);
    }
}

fn record_loaded(
    map: &mut BTreeMap<String, LoadedCredential>,
    name: &str,
    file: &str,
    loader_fn: &str,
    required: bool,
) {
    map.entry(name.to_string())
        .and_modify(|existing| {
            existing.required |= required;
        })
        .or_insert_with(|| LoadedCredential {
            name: name.to_string(),
            source_file: file.to_string(),
            loader_fn: loader_fn.to_string(),
            required,
        });
}

fn conventional_bin_name(rel: &str) -> Option<String> {
    let idx = rel.find("/src/bin/").or_else(|| rel.find("/bin/"))?;
    let after = &rel[idx..];
    let after_bin = after
        .strip_prefix("/src/bin/")
        .or_else(|| after.strip_prefix("/bin/"))?;
    if let Some(stem) = after_bin.strip_suffix(".rs") {
        if !stem.contains('/') {
            return Some(stem.to_string());
        }
    }
    None
}

fn is_followable_callee(name: &str) -> bool {
    name.starts_with("load_")
        || name.starts_with("read_")
        || name.contains("credential")
        || name.contains("token")
        || name == "run"
        || name == "main"
}

struct CredFileVisitor {
    file: String,
    fns: Vec<FnCredentialFacts>,
}

impl<'ast> Visit<'ast> for CredFileVisitor {
    fn visit_item(&mut self, item: &'ast Item) {
        if attrs_are_test_only(item_attrs(item)) {
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        if attrs_are_test_only(&node.attrs) {
            return;
        }
        let mut body_visitor = FnBodyVisitor::new(
            self.file.clone(),
            node.sig.ident.to_string(),
            return_type_is_option(&node.sig.output),
        );
        body_visitor.visit_block(&node.block);
        self.fns.push(body_visitor.facts);
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if attrs_are_test_only(impl_item_attrs(item)) {
            return;
        }
        if let ImplItem::Fn(f) = item {
            let mut body_visitor = FnBodyVisitor::new(
                self.file.clone(),
                f.sig.ident.to_string(),
                return_type_is_option(&f.sig.output),
            );
            body_visitor.visit_block(&f.block);
            self.fns.push(body_visitor.facts);
        }
    }

    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        if attrs_are_test_only(trait_item_attrs(item)) {
            return;
        }
        visit::visit_trait_item(self, item);
    }
}

fn return_type_is_option(output: &ReturnType) -> bool {
    let ReturnType::Type(_, ty) = output else {
        return false;
    };
    type_contains_option(ty)
}

fn type_contains_option(ty: &Type) -> bool {
    match ty {
        Type::Path(tp) => {
            for seg in &tp.path.segments {
                let ident = seg.ident.to_string();
                if ident == "Option" {
                    return true;
                }
                if ident == "Result" {
                    if let syn::PathArguments::AngleBracketed(ab) = &seg.arguments {
                        if let Some(syn::GenericArgument::Type(ok_ty)) = ab.args.first() {
                            return type_contains_option(ok_ty);
                        }
                    }
                }
            }
            false
        }
        _ => false,
    }
}

struct FnBodyVisitor {
    facts: FnCredentialFacts,
}

impl FnBodyVisitor {
    fn new(file: String, name: String, returns_option: bool) -> Self {
        Self {
            facts: FnCredentialFacts {
                file,
                name,
                returns_option,
                ..FnCredentialFacts::default()
            },
        }
    }
}

impl<'ast> Visit<'ast> for FnBodyVisitor {
    fn visit_item(&mut self, item: &'ast Item) {
        if attrs_are_test_only(item_attrs(item)) {
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if !attrs_are_test_only(&local.attrs) {
            visit::visit_local(self, local);
        }
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if attrs_are_test_only(expr_attrs(expr)) {
            return;
        }
        visit::visit_expr(self, expr);
    }

    fn visit_expr_lit(&mut self, node: &'ast ExprLit) {
        if let Lit::Str(s) = &node.lit {
            let val = s.value();
            if val == "CREDENTIALS_DIRECTORY" {
                self.facts.uses_credentials_dir = true;
            }
        }
        visit::visit_expr_lit(self, node);
    }

    fn visit_expr_macro(&mut self, node: &'ast ExprMacro) {
        let macro_name = node
            .mac
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        if macro_name == "format" {
            for tt in node.mac.tokens.clone() {
                if let proc_macro2::TokenTree::Literal(lit) = tt {
                    if let Ok(Lit::Str(s)) = syn::parse_str::<Lit>(&lit.to_string()) {
                        let val = s.value();
                        // Match `format!("{directory}/runner.token")`
                        if let Some((_, file_name)) = val.rsplit_once("}/") {
                            if is_credential_filename(file_name) {
                                self.facts.direct_literals.insert(file_name.to_string());
                            }
                        }
                    }
                }
            }
        }
        visit::visit_expr_macro(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        let method = node.method.to_string();
        if method == "join" {
            if let Some(arg) = node.args.first().and_then(extract_str_literal) {
                if is_credential_filename(&arg) {
                    self.facts.direct_literals.insert(arg);
                }
            }
        } else if method == "strip_prefix" {
            if let Some(arg) = node.args.first().and_then(extract_str_literal) {
                if arg.ends_with('.') && arg.len() >= 4 {
                    self.facts.dynamic_prefixes.insert(arg);
                }
            }
        } else if method == "strip_suffix" {
            if let Some(arg) = node.args.first().and_then(extract_str_literal) {
                if arg == ".token" || arg == ".hmac" || arg == ".secret" {
                    self.facts.dynamic_suffixes.insert(arg);
                }
            }
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast ExprCall) {
        if let Expr::Path(ep) = node.func.as_ref() {
            if let Some(last) = ep.path.segments.last() {
                let callee = last.ident.to_string();
                self.facts.called_fns.insert(callee.clone());

                if callee == "load_scoped_token" {
                    if let Some(name) = node.args.get(1).and_then(extract_str_literal) {
                        if is_credential_filename(&name) {
                            self.facts.scoped_token_calls.push(name);
                        }
                    }
                } else if callee == "load_paired_hmac_credentials" {
                    if let (Some(tok), Some(hmac)) = (
                        node.args.get(1).and_then(extract_str_literal),
                        node.args.get(2).and_then(extract_str_literal),
                    ) {
                        if is_credential_filename(&tok) && is_credential_filename(&hmac) {
                            self.facts.paired_hmac_calls.push((tok, hmac));
                        }
                    }
                }
            }
        }
        visit::visit_expr_call(self, node);
    }
}

fn is_credential_filename(s: &str) -> bool {
    !s.is_empty()
        && !s.contains('/')
        && !s.contains('{')
        && !s.contains(' ')
        && (s.ends_with(".token")
            || s.ends_with(".hmac")
            || s.ends_with(".secret")
            || s.ends_with(".key")
            || s.ends_with(".password")
            || s == "token")
}

fn extract_str_literal(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Lit(ExprLit {
            lit: Lit::Str(s), ..
        }) => Some(s.value()),
        Expr::Group(g) => extract_str_literal(&g.expr),
        Expr::Paren(p) => extract_str_literal(&p.expr),
        _ => None,
    }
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
