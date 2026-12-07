use crate::syntax::{source_span, DeclarationKind, Implementation, SyntaxError};
use quote::ToTokens;
use std::collections::BTreeSet;
use syn::{spanned::Spanned, visit::Visit};

use super::syntax_helpers::*;
use super::*;

pub(super) struct Extractor<'a> {
    pub(super) declarations: Vec<AstDecl>,
    pub(super) imports: Vec<AstImport>,
    pub(super) modules: Vec<AstModuleLink>,
    pub(super) inline_ancestors: Vec<AstInlineAncestor>,
    pub(super) includes: BTreeSet<String>,
    pub(super) file_refs: BTreeSet<String>,
    pub(super) imports_truncated: bool,
    pub(super) references_truncated: bool,
    pub(super) has_item_macros: bool,
    pub(super) has_dynamic_include: bool,
    pub(super) total_nodes: usize,
    pub(super) depth: usize,
    pub(super) limits: &'a AstGraphLimits,
    pub(super) failure: Option<SyntaxError>,
}

impl<'a> Extractor<'a> {
    fn merge_collector(&mut self, collector: RefCollector) -> Vec<String> {
        if collector.truncated {
            self.references_truncated = true;
        }
        if collector.has_dynamic_include {
            self.has_dynamic_include = true;
        }
        for mut local_mod in collector.local_modules {
            local_mod.inline_ancestors = self.inline_ancestors.clone();
            self.modules.push(local_mod);
        }
        for inc in collector.includes {
            self.includes.insert(inc);
        }
        let refs: Vec<String> = collector.refs.into_iter().collect();
        for item in &refs {
            if self.file_refs.contains(item) {
                continue;
            }
            if self.file_refs.len() >= self.limits.max_references_per_file {
                self.references_truncated = true;
                break;
            }
            self.file_refs.insert(item.clone());
        }
        refs
    }

    fn emit(&mut self, mut node: AstDecl, nested: impl FnOnce(&mut Self)) {
        if self.failure.is_some() {
            return;
        }
        if self.depth > self.limits.max_syntax_depth {
            self.failure = Some(SyntaxError::DepthLimit {
                limit: self.limits.max_syntax_depth,
                span: node.span,
            });
            return;
        }
        if self.total_nodes == self.limits.max_declarations_per_file {
            self.failure = Some(SyntaxError::NodeLimit {
                limit: self.limits.max_declarations_per_file,
                span: node.span,
            });
            return;
        }
        self.total_nodes += 1;
        let siblings = std::mem::take(&mut self.declarations);
        self.depth += 1;
        nested(self);
        self.depth -= 1;
        node.children = std::mem::replace(&mut self.declarations, siblings);
        self.declarations.push(node);
    }

    fn fields(&mut self, fields: &syn::Fields) {
        for (index, field) in fields.iter().enumerate() {
            if self.failure.is_some() {
                break;
            }
            let (visibility, visibility_path) = extract_visibility(&field.vis);
            let attrs = extract_attrs(&field.attrs, false);
            let mut collector = RefCollector::new(self.limits.max_references_per_decl);
            collector.visit_type(&field.ty);
            let references = self.merge_collector(collector);
            let name = field
                .ident
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| index.to_string());
            self.emit(
                AstDecl {
                    kind: DeclarationKind::Field,
                    name,
                    visibility,
                    visibility_path,
                    span: source_span(field.span()),
                    attrs,
                    references,
                    children: Vec::new(),
                    implementation: None,
                },
                |_| {},
            );
        }
    }
}

impl<'ast> Visit<'ast> for Extractor<'_> {
    fn visit_file(&mut self, file: &'ast syn::File) {
        for item in &file.items {
            if self.failure.is_some() {
                break;
            }
            self.visit_item(item);
        }
    }

    fn visit_item(&mut self, item: &'ast syn::Item) {
        if self.failure.is_some() {
            return;
        }
        match item {
            syn::Item::Use(item) => {
                let (visibility, _) = extract_visibility(&item.vis);
                let span = source_span(item.span());
                flatten_use_tree(
                    "",
                    &item.tree,
                    visibility,
                    span,
                    self.limits.max_imports_per_file,
                    &mut self.imports,
                    &mut self.imports_truncated,
                );
            }
            syn::Item::ExternCrate(item) => {
                if self.imports.len() >= self.limits.max_imports_per_file {
                    self.imports_truncated = true;
                } else {
                    let (visibility, _) = extract_visibility(&item.vis);
                    let reexport = !matches!(visibility, AstVisibility::Private);
                    self.imports.push(AstImport {
                        path: item.ident.to_string(),
                        alias: item.rename.as_ref().map(|(_, ident)| ident.to_string()),
                        reexport,
                        extern_crate: true,
                        visibility,
                        span: source_span(item.span()),
                    });
                }
            }
            syn::Item::Mod(item) => self.visit_item_mod(item),
            syn::Item::Trait(item) => self.visit_item_trait(item),
            syn::Item::Impl(item) => self.visit_item_impl(item),
            syn::Item::Struct(item) => self.visit_item_struct(item),
            syn::Item::Enum(item) => self.visit_item_enum(item),
            syn::Item::Union(item) => self.visit_item_union(item),
            syn::Item::Fn(item) => {
                let (visibility, visibility_path) = extract_visibility(&item.vis);
                let extern_abi = item.sig.abi.is_some() && matches!(visibility, AstVisibility::Pub);
                let attrs = extract_attrs(&item.attrs, extern_abi);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_item_fn(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::Function,
                        name: item.sig.ident.to_string(),
                        visibility,
                        visibility_path,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::Item::Type(item) => {
                let (visibility, visibility_path) = extract_visibility(&item.vis);
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_item_type(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::TypeAlias,
                        name: item.ident.to_string(),
                        visibility,
                        visibility_path,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::Item::Const(item) => {
                let (visibility, visibility_path) = extract_visibility(&item.vis);
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_item_const(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::Constant,
                        name: item.ident.to_string(),
                        visibility,
                        visibility_path,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::Item::Static(item) => {
                let (visibility, visibility_path) = extract_visibility(&item.vis);
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_item_static(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::Static,
                        name: item.ident.to_string(),
                        visibility,
                        visibility_path,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::Item::Macro(item) => {
                let attrs = extract_attrs(&item.attrs, false);
                let mac_last = item
                    .mac
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident.to_string())
                    .unwrap_or_default();
                let is_literal_include = mac_last == "include"
                    && item.ident.is_none()
                    && syn::parse2::<syn::LitStr>(item.mac.tokens.clone()).is_ok();
                if !is_literal_include && item.ident.is_none() {
                    self.has_item_macros = true;
                }
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_macro(&item.mac);
                let references = self.merge_collector(collector);
                let name = item
                    .ident
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| compact_tokens(&item.mac.path));
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::Macro,
                        name,
                        visibility: AstVisibility::Private,
                        visibility_path: None,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            _ => {}
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let (visibility, visibility_path) = extract_visibility(&item.vis);
        let attrs = extract_attrs(&item.attrs, false);
        let span = source_span(item.span());
        let name = item.ident.to_string();
        let inline = item.content.is_some();
        self.modules.push(AstModuleLink {
            name: name.clone(),
            inline,
            path_override: attrs.path_override.clone(),
            inline_ancestors: self.inline_ancestors.clone(),
            visibility,
            attrs: attrs.clone(),
            span,
        });
        let ancestor_entry = if inline {
            Some(AstInlineAncestor {
                name: name.clone(),
                path_override: attrs.path_override.clone(),
                cfg_path_overrides: attrs.cfg_path_overrides.clone(),
                cfg: attrs.cfg.clone(),
            })
        } else {
            None
        };
        self.emit(
            AstDecl {
                kind: DeclarationKind::Module,
                name,
                visibility,
                visibility_path,
                span,
                attrs,
                references: Vec::new(),
                children: Vec::new(),
                implementation: None,
            },
            |extractor| {
                if let Some((_, items)) = &item.content {
                    if let Some(ancestor) = ancestor_entry {
                        extractor.inline_ancestors.push(ancestor);
                    }
                    for child in items {
                        if extractor.failure.is_some() {
                            break;
                        }
                        extractor.visit_item(child);
                    }
                    extractor.inline_ancestors.pop();
                }
            },
        );
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        let (visibility, visibility_path) = extract_visibility(&item.vis);
        let attrs = extract_attrs(&item.attrs, false);
        let mut collector = RefCollector::new(self.limits.max_references_per_decl);
        for bound in &item.supertraits {
            collector.visit_type_param_bound(bound);
        }
        collector.visit_generics(&item.generics);
        let references = self.merge_collector(collector);
        self.emit(
            AstDecl {
                kind: DeclarationKind::Trait,
                name: item.ident.to_string(),
                visibility,
                visibility_path: visibility_path.clone(),
                span: source_span(item.span()),
                attrs,
                references,
                children: Vec::new(),
                implementation: None,
            },
            |extractor| {
                for member in &item.items {
                    if extractor.failure.is_some() {
                        break;
                    }
                    extractor.visit_trait_item(member);
                }
            },
        );
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        let attrs = extract_attrs(&item.attrs, false);
        let target = item.self_ty.to_token_stream().to_string();
        let trait_path = item
            .trait_
            .as_ref()
            .map(|(_, path, _)| path.to_token_stream().to_string());
        let negative = item
            .trait_
            .as_ref()
            .is_some_and(|(not, _, _)| not.is_some());
        let name = match &trait_path {
            Some(path) => format!("{}{path} for {target}", if negative { "!" } else { "" }),
            None => target.clone(),
        };
        let mut collector = RefCollector::new(self.limits.max_references_per_decl);
        collector.visit_type(&item.self_ty);
        if let Some((_, path, _)) = &item.trait_ {
            collector.visit_path(path);
        }
        collector.visit_generics(&item.generics);
        let references = self.merge_collector(collector);
        self.emit(
            AstDecl {
                kind: DeclarationKind::Impl,
                name,
                visibility: AstVisibility::Private,
                visibility_path: None,
                span: source_span(item.span()),
                attrs,
                references,
                children: Vec::new(),
                implementation: Some(Implementation {
                    target,
                    trait_path,
                    negative,
                    is_unsafe: item.unsafety.is_some(),
                }),
            },
            |extractor| {
                for member in &item.items {
                    if extractor.failure.is_some() {
                        break;
                    }
                    extractor.visit_impl_item(member);
                }
            },
        );
    }

    fn visit_trait_item(&mut self, item: &'ast syn::TraitItem) {
        if self.failure.is_some() {
            return;
        }
        match item {
            syn::TraitItem::Fn(item) => {
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_trait_item_fn(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::TraitMethod,
                        name: item.sig.ident.to_string(),
                        visibility: AstVisibility::Pub,
                        visibility_path: None,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::TraitItem::Type(item) => {
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_trait_item_type(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::AssociatedType,
                        name: item.ident.to_string(),
                        visibility: AstVisibility::Pub,
                        visibility_path: None,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::TraitItem::Const(item) => {
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_trait_item_const(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::Constant,
                        name: item.ident.to_string(),
                        visibility: AstVisibility::Pub,
                        visibility_path: None,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::TraitItem::Macro(item) => {
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_macro(&item.mac);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::Macro,
                        name: compact_tokens(&item.mac.path),
                        visibility: AstVisibility::Private,
                        visibility_path: None,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            _ => {}
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if self.failure.is_some() {
            return;
        }
        match item {
            syn::ImplItem::Fn(item) => {
                let (visibility, visibility_path) = extract_visibility(&item.vis);
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_impl_item_fn(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::ImplMethod,
                        name: item.sig.ident.to_string(),
                        visibility,
                        visibility_path,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::ImplItem::Type(item) => {
                let (visibility, visibility_path) = extract_visibility(&item.vis);
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_impl_item_type(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::AssociatedType,
                        name: item.ident.to_string(),
                        visibility,
                        visibility_path,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::ImplItem::Const(item) => {
                let (visibility, visibility_path) = extract_visibility(&item.vis);
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_impl_item_const(item);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::Constant,
                        name: item.ident.to_string(),
                        visibility,
                        visibility_path,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            syn::ImplItem::Macro(item) => {
                let attrs = extract_attrs(&item.attrs, false);
                let mut collector = RefCollector::new(self.limits.max_references_per_decl);
                collector.visit_macro(&item.mac);
                let references = self.merge_collector(collector);
                self.emit(
                    AstDecl {
                        kind: DeclarationKind::Macro,
                        name: compact_tokens(&item.mac.path),
                        visibility: AstVisibility::Private,
                        visibility_path: None,
                        span: source_span(item.span()),
                        attrs,
                        references,
                        children: Vec::new(),
                        implementation: None,
                    },
                    |_| {},
                );
            }
            _ => {}
        }
    }

    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        let (visibility, visibility_path) = extract_visibility(&item.vis);
        let attrs = extract_attrs(&item.attrs, false);
        let mut collector = RefCollector::new(self.limits.max_references_per_decl);
        collector.visit_generics(&item.generics);
        let references = self.merge_collector(collector);
        self.emit(
            AstDecl {
                kind: DeclarationKind::Struct,
                name: item.ident.to_string(),
                visibility,
                visibility_path: visibility_path.clone(),
                span: source_span(item.span()),
                attrs,
                references,
                children: Vec::new(),
                implementation: None,
            },
            |extractor| extractor.fields(&item.fields),
        );
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        let (visibility, visibility_path) = extract_visibility(&item.vis);
        let attrs = extract_attrs(&item.attrs, false);
        let mut collector = RefCollector::new(self.limits.max_references_per_decl);
        collector.visit_generics(&item.generics);
        let references = self.merge_collector(collector);
        self.emit(
            AstDecl {
                kind: DeclarationKind::Enum,
                name: item.ident.to_string(),
                visibility,
                visibility_path: visibility_path.clone(),
                span: source_span(item.span()),
                attrs,
                references,
                children: Vec::new(),
                implementation: None,
            },
            |extractor| {
                for variant in &item.variants {
                    if extractor.failure.is_some() {
                        break;
                    }
                    let v_attrs = extract_attrs(&variant.attrs, false);
                    extractor.emit(
                        AstDecl {
                            kind: DeclarationKind::Variant,
                            name: variant.ident.to_string(),
                            visibility,
                            visibility_path: visibility_path.clone(),
                            span: source_span(variant.span()),
                            attrs: v_attrs,
                            references: Vec::new(),
                            children: Vec::new(),
                            implementation: None,
                        },
                        |inner| inner.fields(&variant.fields),
                    );
                }
            },
        );
    }

    fn visit_item_union(&mut self, item: &'ast syn::ItemUnion) {
        let (visibility, visibility_path) = extract_visibility(&item.vis);
        let attrs = extract_attrs(&item.attrs, false);
        let mut collector = RefCollector::new(self.limits.max_references_per_decl);
        collector.visit_generics(&item.generics);
        let references = self.merge_collector(collector);
        self.emit(
            AstDecl {
                kind: DeclarationKind::Union,
                name: item.ident.to_string(),
                visibility,
                visibility_path: visibility_path.clone(),
                span: source_span(item.span()),
                attrs,
                references,
                children: Vec::new(),
                implementation: None,
            },
            |extractor| {
                let named = syn::Fields::Named(item.fields.clone());
                extractor.fields(&named);
            },
        );
    }
}
