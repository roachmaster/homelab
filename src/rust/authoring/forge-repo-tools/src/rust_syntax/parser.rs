use super::{
    ImplDecl, ImplMethodDecl, ImportDecl, InlineModuleParsed, ItemDecl, MacroCallInfo, ModDeclInfo,
    ParseErrorInfo, ParsedFile,
};
use quote::ToTokens;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, Item, UseTree, Visibility};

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
                    no_mangle: has_attr(&f.attrs, "no_mangle") || has_attr(&f.attrs, "export_name"),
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
                    no_mangle: false,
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
                    no_mangle: false,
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
                    no_mangle: false,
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
                    no_mangle: false,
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
                    no_mangle: false,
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
                        no_mangle: false,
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
                    no_mangle: has_attr(&s.attrs, "no_mangle") || has_attr(&s.attrs, "export_name"),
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
                        no_mangle: false,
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
                        no_mangle: false,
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
