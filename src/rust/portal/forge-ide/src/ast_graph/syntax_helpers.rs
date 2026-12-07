use crate::syntax::{preflight, source_span, SourceSpan, SyntaxError, MAX_DECLARATION_DEPTH};
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::BTreeSet;
use syn::{punctuated::Punctuated, spanned::Spanned, visit::Visit, Token};

use super::extractor::Extractor;
use super::*;

/// Pure bounded Rust AST graph extraction for one source file.
pub fn analyze_file(source: &str, limits: &AstGraphLimits) -> Result<AstFileSyntax, SyntaxError> {
    if limits.max_declarations_per_file == 0
        || limits.max_syntax_depth == 0
        || limits.max_syntax_depth > MAX_DECLARATION_DEPTH
    {
        return Err(SyntaxError::InvalidLimits {
            max_nodes: limits.max_declarations_per_file,
            max_depth: limits.max_syntax_depth,
        });
    }
    let tokens = preflight(source, limits.max_syntax_depth)?;
    let file: syn::File = syn::parse2(tokens).map_err(|error| SyntaxError::Parse {
        message: error.to_string(),
        span: source_span(error.span()),
    })?;
    let mut extractor = Extractor {
        declarations: Vec::new(),
        imports: Vec::new(),
        modules: Vec::new(),
        inline_ancestors: Vec::new(),
        includes: BTreeSet::new(),
        file_refs: BTreeSet::new(),
        imports_truncated: false,
        references_truncated: false,
        has_item_macros: false,
        has_dynamic_include: false,
        total_nodes: 0,
        depth: 1,
        limits,
        failure: None,
    };
    extractor.visit_file(&file);
    if let Some(error) = extractor.failure {
        return Err(error);
    }
    Ok(AstFileSyntax {
        imports: extractor.imports,
        modules: extractor.modules,
        includes: extractor.includes.into_iter().collect(),
        declarations: extractor.declarations,
        file_references: extractor.file_refs.into_iter().collect(),
        imports_truncated: extractor.imports_truncated,
        references_truncated: extractor.references_truncated,
        has_item_macros: extractor.has_item_macros,
        has_dynamic_include: extractor.has_dynamic_include,
    })
}

pub(super) fn extract_visibility(vis: &syn::Visibility) -> (AstVisibility, Option<String>) {
    match vis {
        syn::Visibility::Public(_) => (AstVisibility::Pub, None),
        syn::Visibility::Restricted(res) => {
            let path = compact_tokens(&res.path);
            if path == "crate" {
                (AstVisibility::PubCrate, None)
            } else if path == "super" {
                (AstVisibility::PubSuper, None)
            } else {
                (AstVisibility::PubIn, Some(path))
            }
        }
        syn::Visibility::Inherited => (AstVisibility::Private, None),
    }
}

pub(super) fn compact_tokens(tokens: &impl ToTokens) -> String {
    tokens
        .to_token_stream()
        .to_string()
        .replace(" :: ", "::")
        .replace(" < ", "<")
        .replace(" >", ">")
        .replace(" , ", ", ")
}

pub(super) fn extract_cfg_attr_paths(tokens: &TokenStream, out: &mut Vec<String>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(items) = syn::parse::Parser::parse2(
        Punctuated::<syn::Meta, Token![,]>::parse_terminated,
        tokens.clone(),
    ) else {
        return;
    };
    for meta in items.into_iter().skip(1) {
        let path_str = compact_tokens(meta.path());
        if path_str == "path" {
            if let syn::Meta::NameValue(nv) = meta {
                if let syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) = nv.value
                {
                    let val = s.value();
                    if !out.contains(&val) {
                        out.push(val);
                    }
                }
            }
        } else if path_str == "cfg_attr" {
            if let syn::Meta::List(list) = meta {
                extract_cfg_attr_paths(&list.tokens, out, depth + 1);
            }
        }
    }
}

pub(super) fn extract_attrs(attrs: &[syn::Attribute], extra_exported: bool) -> AstAttrs {
    let mut out = AstAttrs {
        exported: extra_exported,
        ..AstAttrs::default()
    };
    for attr in attrs {
        let path_str = compact_tokens(attr.path());
        if path_str == "cfg" || path_str == "cfg_attr" {
            if let syn::Meta::List(list) = &attr.meta {
                out.cfg.push(compact_tokens(&list.tokens));
                if path_str == "cfg_attr" {
                    extract_cfg_attr_paths(&list.tokens, &mut out.cfg_path_overrides, 0);
                }
            }
        } else if path_str == "test" || path_str.ends_with("::test") {
            out.is_test = true;
        } else if path_str == "no_mangle"
            || path_str == "export_name"
            || path_str == "wasm_bindgen"
            || path_str.ends_with("::wasm_bindgen")
        {
            out.exported = true;
        } else if path_str == "path" {
            if let syn::Meta::NameValue(nv) = &attr.meta {
                if let syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) = &nv.value
                {
                    out.path_override = Some(s.value());
                }
            }
        } else if path_str == "allow" || path_str == "expect" {
            if let syn::Meta::List(list) = &attr.meta {
                let text = list.tokens.to_string();
                if text
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .any(|tok| tok == "dead_code")
                {
                    out.allow_dead_code = true;
                }
            }
        }
    }
    out
}

pub(super) fn flatten_use_tree(
    prefix: &str,
    tree: &syn::UseTree,
    visibility: AstVisibility,
    span: SourceSpan,
    limit: usize,
    out: &mut Vec<AstImport>,
    truncated: &mut bool,
) {
    if *truncated {
        return;
    }
    let reexport = !matches!(visibility, AstVisibility::Private);
    match tree {
        syn::UseTree::Path(path) => {
            let seg = path.ident.to_string();
            let next = if prefix.is_empty() {
                seg
            } else {
                format!("{prefix}::{seg}")
            };
            flatten_use_tree(&next, &path.tree, visibility, span, limit, out, truncated);
        }
        syn::UseTree::Name(name) => {
            if out.len() >= limit {
                *truncated = true;
                return;
            }
            let ident = name.ident.to_string();
            let full = if prefix.is_empty() {
                ident
            } else if ident == "self" {
                prefix.to_owned()
            } else {
                format!("{prefix}::{ident}")
            };
            out.push(AstImport {
                path: full,
                alias: None,
                reexport,
                extern_crate: false,
                visibility,
                span,
            });
        }
        syn::UseTree::Rename(rename) => {
            if out.len() >= limit {
                *truncated = true;
                return;
            }
            let ident = rename.ident.to_string();
            let full = if prefix.is_empty() {
                ident
            } else if ident == "self" {
                prefix.to_owned()
            } else {
                format!("{prefix}::{ident}")
            };
            out.push(AstImport {
                path: full,
                alias: Some(rename.rename.to_string()),
                reexport,
                extern_crate: false,
                visibility,
                span,
            });
        }
        syn::UseTree::Glob(_) => {
            if out.len() >= limit {
                *truncated = true;
                return;
            }
            let full = if prefix.is_empty() {
                "*".to_owned()
            } else {
                format!("{prefix}::*")
            };
            out.push(AstImport {
                path: full,
                alias: None,
                reexport,
                extern_crate: false,
                visibility,
                span,
            });
        }
        syn::UseTree::Group(group) => {
            for item in &group.items {
                if *truncated {
                    break;
                }
                flatten_use_tree(prefix, item, visibility, span, limit, out, truncated);
            }
        }
    }
}

pub(super) fn is_ignored_ident(name: &str) -> bool {
    matches!(
        name,
        "self" | "Self" | "super" | "crate" | "true" | "false" | "_"
    )
}

pub(super) struct RefCollector {
    pub(super) refs: BTreeSet<String>,
    pub(super) includes: BTreeSet<String>,
    pub(super) local_modules: Vec<AstModuleLink>,
    pub(super) has_dynamic_include: bool,
    pub(super) limit: usize,
    pub(super) truncated: bool,
}

impl RefCollector {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            refs: BTreeSet::new(),
            includes: BTreeSet::new(),
            local_modules: Vec::new(),
            has_dynamic_include: false,
            limit,
            truncated: false,
        }
    }

    fn record(&mut self, value: String) {
        if value.is_empty() || is_ignored_ident(&value) {
            return;
        }
        if self.refs.contains(&value) {
            return;
        }
        if self.refs.len() >= self.limit {
            self.truncated = true;
            return;
        }
        self.refs.insert(value);
    }

    fn record_path(&mut self, path: &syn::Path) {
        let mut parts = Vec::with_capacity(path.segments.len());
        for seg in &path.segments {
            let ident = seg.ident.to_string();
            if !is_ignored_ident(&ident) {
                parts.push(ident);
            }
        }
        if parts.is_empty() {
            return;
        }
        if parts.len() > 1 {
            self.record(parts.join("::"));
        }
        if let Some(last) = parts.last() {
            self.record(last.clone());
        }
    }

    fn scan_macro_tokens(&mut self, tokens: TokenStream, macro_name: &str) {
        if macro_name == "include" {
            if let Ok(lit) = syn::parse2::<syn::LitStr>(tokens.clone()) {
                self.includes.insert(lit.value());
            } else {
                self.has_dynamic_include = true;
            }
        }
        let mut stack = vec![tokens.into_iter()];
        let mut seen = 0usize;
        while let Some(iter) = stack.last_mut() {
            let Some(tree) = iter.next() else {
                stack.pop();
                continue;
            };
            seen += 1;
            if seen > 4_096 {
                self.truncated = true;
                break;
            }
            match tree {
                TokenTree::Ident(ident) => self.record(ident.to_string()),
                TokenTree::Group(group) if stack.len() < 32 => {
                    stack.push(group.stream().into_iter());
                }
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for RefCollector {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.record_path(path);
        syn::visit::visit_path(self, path);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.record(call.method.to_string());
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_field(&mut self, expr: &'ast syn::ExprField) {
        if let syn::Member::Named(ident) = &expr.member {
            self.record(ident.to_string());
        }
        syn::visit::visit_expr_field(self, expr);
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if item.content.is_none() {
            let (visibility, _) = extract_visibility(&item.vis);
            let attrs = extract_attrs(&item.attrs, false);
            self.local_modules.push(AstModuleLink {
                name: item.ident.to_string(),
                inline: false,
                path_override: attrs.path_override.clone(),
                inline_ancestors: Vec::new(),
                visibility,
                attrs,
                span: source_span(item.span()),
            });
        }
        syn::visit::visit_item_mod(self, item);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.record_path(&mac.path);
        let name = mac
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        self.scan_macro_tokens(mac.tokens.clone(), &name);
    }
}
