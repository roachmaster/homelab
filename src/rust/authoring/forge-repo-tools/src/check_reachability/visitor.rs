//! `syn::visit::Visit` extractor for production Rust files (stripping `#[cfg(test)]`
//! and `test-doubles` items/expressions).

use super::ast_scan::{
    attrs_are_test_only, FileFacts, PullSite, RegistrarDecl, RegistrarKind, RouteKeySite,
};
use proc_macro2::{TokenStream, TokenTree};
use std::collections::BTreeSet;
use std::path::Path;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ExprCall, ExprLit, ExprMacro, ExprMethodCall, ExprPath, ExprStruct, ImplItem,
    Item, ItemConst, ItemFn, Lit, TraitItem, UseTree, Visibility,
};

pub(crate) struct ProdFileVisitor {
    facts: FileFacts,
    fn_stack: Vec<String>,
    current_impl_type: Option<String>,
}

impl ProdFileVisitor {
    pub(crate) fn new(
        rel_path: String,
        crate_name: String,
        crate_ident: String,
        module_path: String,
        is_bin: bool,
    ) -> Self {
        Self {
            facts: FileFacts {
                rel_path,
                crate_name,
                crate_ident,
                module_path,
                is_bin,
                ..FileFacts::default()
            },
            fn_stack: Vec::new(),
            current_impl_type: None,
        }
    }

    pub(crate) fn finish(mut self) -> FileFacts {
        // Resolve const-backed group_ids for PreparedGroup registrars.
        for reg in &mut self.facts.registrars {
            if let Some(ref raw_id) = reg.group_id {
                if let Some(resolved) = self.facts.defined_consts.get(raw_id) {
                    reg.group_id = Some(resolved.clone());
                }
            }
        }
        self.facts
    }

    fn current_fn_label(&self) -> String {
        let fn_name = self
            .fn_stack
            .last()
            .cloned()
            .unwrap_or_else(|| "<top_level>".into());
        if let Some(ty) = &self.current_impl_type {
            format!("{ty}::{fn_name}")
        } else {
            fn_name
        }
    }

    fn record_use_tree(&mut self, prefix: &mut Vec<String>, tree: &UseTree, is_pub: bool) {
        match tree {
            UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                self.record_use_tree(prefix, &p.tree, is_pub);
                prefix.pop();
            }
            UseTree::Name(n) => {
                let mut full = prefix.clone();
                full.push(n.ident.to_string());
                self.facts.referenced_idents.insert(n.ident.to_string());
                if is_pub {
                    self.facts.pub_use_paths.push(full.clone());
                }
                self.facts.use_paths.push(full);
            }
            UseTree::Rename(r) => {
                let mut full = prefix.clone();
                full.push(r.ident.to_string());
                self.facts.referenced_idents.insert(r.ident.to_string());
                if is_pub {
                    self.facts.pub_use_paths.push(full.clone());
                }
                self.facts.use_paths.push(full);
            }
            UseTree::Glob(_) => {
                let mut full = prefix.clone();
                full.push("*".into());
                if is_pub {
                    self.facts.pub_use_paths.push(full.clone());
                }
                self.facts.use_paths.push(full);
            }
            UseTree::Group(g) => {
                for item in &g.items {
                    self.record_use_tree(prefix, item, is_pub);
                }
            }
        }
    }

    fn scan_macro_tokens(&mut self, tokens: TokenStream, macro_name: &str) {
        let mut first_lit = true;
        for tt in tokens {
            match tt {
                TokenTree::Ident(id) => {
                    self.facts.referenced_idents.insert(id.to_string());
                }
                TokenTree::Literal(lit) => {
                    if let Ok(syn::Lit::Str(s)) = syn::parse_str::<syn::Lit>(&lit.to_string()) {
                        let val = s.value();
                        if first_lit
                            && macro_name == "render_template"
                            && val.starts_with("contracts/")
                        {
                            self.facts.template_contracts.insert(val.clone());
                        }
                        first_lit = false;
                        self.facts.string_literals.insert(val);
                    }
                }
                TokenTree::Group(g) => {
                    self.scan_macro_tokens(g.stream(), macro_name);
                }
                TokenTree::Punct(_) => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for ProdFileVisitor {
    fn visit_item(&mut self, item: &'ast Item) {
        if attrs_are_test_only(item_attrs(item)) {
            return;
        }
        match item {
            Item::Use(u) => {
                let is_pub = !matches!(u.vis, Visibility::Inherited);
                let mut prefix = Vec::new();
                self.record_use_tree(&mut prefix, &u.tree, is_pub);
            }
            Item::Mod(m) => {
                if m.content.is_none() {
                    record_child_mod(&self.facts.rel_path, m, &mut self.facts.child_mod_files);
                }
                visit::visit_item_mod(self, m);
            }
            Item::Fn(f) => {
                self.visit_item_fn(f);
            }
            Item::Struct(s) => {
                self.facts.defined_types.insert(s.ident.to_string());
                visit::visit_item_struct(self, s);
            }
            Item::Enum(e) => {
                self.facts.defined_types.insert(e.ident.to_string());
                visit::visit_item_enum(self, e);
            }
            Item::Trait(t) => {
                self.facts.defined_types.insert(t.ident.to_string());
                visit::visit_item_trait(self, t);
            }
            Item::Type(t) => {
                self.facts.defined_types.insert(t.ident.to_string());
                visit::visit_item_type(self, t);
            }
            Item::Const(c) => {
                self.visit_item_const(c);
            }
            Item::Impl(imp) => {
                let prev = self.current_impl_type.take();
                if let syn::Type::Path(tp) = imp.self_ty.as_ref() {
                    if let Some(last) = tp.path.segments.last() {
                        self.current_impl_type = Some(last.ident.to_string());
                    }
                }
                visit::visit_item_impl(self, imp);
                self.current_impl_type = prev;
            }
            Item::Macro(m) => {
                let macro_name = m
                    .mac
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident.to_string())
                    .unwrap_or_default();
                self.scan_macro_tokens(m.mac.tokens.clone(), &macro_name);
            }
            _ => visit::visit_item(self, item),
        }
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        if attrs_are_test_only(&node.attrs) {
            return;
        }
        let name = node.sig.ident.to_string();
        self.facts.defined_fns.insert(name.clone());
        self.fn_stack.push(name);
        visit::visit_item_fn(self, node);
        self.fn_stack.pop();
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if attrs_are_test_only(impl_item_attrs(item)) {
            return;
        }
        if let ImplItem::Fn(f) = item {
            let name = f.sig.ident.to_string();
            self.facts.defined_fns.insert(name.clone());
            self.fn_stack.push(name);
            visit::visit_impl_item_fn(self, f);
            self.fn_stack.pop();
        } else {
            visit::visit_impl_item(self, item);
        }
    }

    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        if attrs_are_test_only(trait_item_attrs(item)) {
            return;
        }
        visit::visit_trait_item(self, item);
    }

    fn visit_item_const(&mut self, node: &'ast ItemConst) {
        if attrs_are_test_only(&node.attrs) {
            return;
        }
        if let Some(lit) = extract_str_literal(&node.expr) {
            self.facts
                .defined_consts
                .insert(node.ident.to_string(), lit.clone());
            self.facts.string_literals.insert(lit);
        }
        visit::visit_item_const(self, node);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if attrs_are_test_only(expr_attrs(expr)) {
            return;
        }
        visit::visit_expr(self, expr);
    }

    fn visit_expr_path(&mut self, node: &'ast ExprPath) {
        let segs: Vec<String> = node
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        for seg in &segs {
            self.facts.referenced_idents.insert(seg.clone());
        }
        if segs.len() >= 2 {
            self.facts.referenced_paths.insert(segs.join("::"));
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        self.facts.referenced_idents.insert(node.method.to_string());
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_lit(&mut self, node: &'ast ExprLit) {
        if let Lit::Str(s) = &node.lit {
            self.facts.string_literals.insert(s.value());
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
        self.scan_macro_tokens(node.mac.tokens.clone(), &macro_name);
        visit::visit_expr_macro(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast ExprCall) {
        if let Expr::Path(ep) = node.func.as_ref() {
            let segs: Vec<String> = ep
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            let s: Vec<&str> = segs.iter().map(String::as_str).collect();
            match s.as_slice() {
                [.., "PreparedGroup", "new"] => {
                    let group_id = node.args.first().and_then(extract_str_or_ident);
                    self.facts.registrars.push(RegistrarDecl {
                        kind: RegistrarKind::PreparedGroup,
                        crate_name: self.facts.crate_name.clone(),
                        file: self.facts.rel_path.clone(),
                        module_path: self.facts.module_path.clone(),
                        fn_name: self.current_fn_label(),
                        group_id,
                        is_in_bin: self.facts.is_bin,
                    });
                }
                [.., "Bridge" | "CoreBridge", "new"] => {
                    self.facts.registrars.push(RegistrarDecl {
                        kind: RegistrarKind::Bridge,
                        crate_name: self.facts.crate_name.clone(),
                        file: self.facts.rel_path.clone(),
                        module_path: self.facts.module_path.clone(),
                        fn_name: self.current_fn_label(),
                        group_id: None,
                        is_in_bin: self.facts.is_bin,
                    });
                }
                [.., "RouteKey", "new"] => {
                    if let Some(dest) = node.args.first().and_then(extract_str_or_ident) {
                        self.facts.route_keys.push(RouteKeySite {
                            file: self.facts.rel_path.clone(),
                            crate_name: self.facts.crate_name.clone(),
                            destination_expr: dest,
                        });
                    }
                }
                _ => {}
            }
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_expr_struct(&mut self, node: &'ast ExprStruct) {
        let segs: Vec<String> = node
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        for seg in &segs {
            self.facts.referenced_idents.insert(seg.clone());
        }
        if segs.last().map(String::as_str) == Some("PullRequest") {
            let mut stream_expr = None;
            let mut consumer_expr = None;
            for field in &node.fields {
                if let syn::Member::Named(ident) = &field.member {
                    match ident.to_string().as_str() {
                        "stream" => stream_expr = extract_str_or_ident(&field.expr),
                        "consumer" => consumer_expr = extract_str_or_ident(&field.expr),
                        _ => {}
                    }
                }
            }
            if let (Some(stream_expr), Some(consumer_expr)) = (stream_expr, consumer_expr) {
                self.facts.pull_sites.push(PullSite {
                    file: self.facts.rel_path.clone(),
                    crate_name: self.facts.crate_name.clone(),
                    stream_expr,
                    consumer_expr,
                });
            }
        }
        visit::visit_expr_struct(self, node);
    }
}

fn record_child_mod(current_rel: &str, m: &syn::ItemMod, out: &mut BTreeSet<String>) {
    let base_dir = Path::new(current_rel)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let explicit_path = m.attrs.iter().find_map(|attr| {
        if !attr.path().is_ident("path") {
            return None;
        }
        if let syn::Meta::NameValue(nv) = &attr.meta {
            extract_str_literal(&nv.value)
        } else {
            None
        }
    });
    if let Some(p) = explicit_path {
        if let Some(norm) = normalize_rel_path(&base_dir.join(p)) {
            out.insert(norm);
        }
        return;
    }
    let name = m.ident.to_string();
    let stem = Path::new(current_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let mod_dir = if matches!(stem, "mod" | "lib" | "main") {
        base_dir.to_path_buf()
    } else {
        base_dir.join(stem)
    };
    for candidate in [
        mod_dir.join(format!("{name}.rs")),
        mod_dir.join(&name).join("mod.rs"),
        base_dir.join(format!("{name}.rs")),
        base_dir.join(&name).join("mod.rs"),
    ] {
        if let Some(norm) = normalize_rel_path(&candidate) {
            out.insert(norm);
        }
    }
}

fn normalize_rel_path(path: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop()?;
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().into_owned());
            }
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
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

fn extract_str_or_ident(expr: &Expr) -> Option<String> {
    if let Some(s) = extract_str_literal(expr) {
        return Some(s);
    }
    match expr {
        Expr::Path(ep) => ep.path.segments.last().map(|s| s.ident.to_string()),
        Expr::MethodCall(mc) => extract_str_or_ident(&mc.receiver),
        Expr::Reference(r) => extract_str_or_ident(&r.expr),
        Expr::Call(c) => {
            if let Expr::Path(ep) = c.func.as_ref() {
                if let Some(last) = ep.path.segments.last() {
                    return Some(last.ident.to_string());
                }
            }
            c.args.first().and_then(extract_str_or_ident)
        }
        Expr::Field(f) => {
            if let syn::Member::Named(id) = &f.member {
                Some(id.to_string())
            } else {
                None
            }
        }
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
