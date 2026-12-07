use super::{
    error::SyntaxError,
    model::{
        source_span, Counts, Declaration, DeclarationKind, Implementation, RustSummary,
        MAX_DECLARATION_DEPTH,
    },
    preflight::preflight,
};
use proc_macro2::Span;
use quote::ToTokens;
use syn::{spanned::Spanned, visit::Visit};

/// Parse one complete Rust source file and produce an outline atomically.
///
/// Top-level declarations have depth 1. Each module member, trait/impl member,
/// enum variant or field adds one level. Only emitted declarations consume the
/// node budget; expressions and omitted syntax do not. Separately, all token
/// trees (including bodies) are limited to 65,536 nodes and delimiter nesting is
/// limited to `max_depth` before AST parsing. A failure returns no partial summary.
/// `max_nodes` must be positive and `max_depth` must be in 1..=128. The caller owns
/// source-byte limits; tokenization precedes token budgets, and neither group
/// depth nor outline depth bounds all recursive grammar paths in `syn`. Parsing
/// does not establish that the source compiles.
pub fn analyze(
    source: &str,
    max_nodes: usize,
    max_depth: usize,
) -> Result<RustSummary, SyntaxError> {
    if max_nodes == 0 || max_depth == 0 || max_depth > MAX_DECLARATION_DEPTH {
        return Err(SyntaxError::InvalidLimits {
            max_nodes,
            max_depth,
        });
    }
    let tokens = preflight(source, max_depth)?;
    let file: syn::File = syn::parse2(tokens).map_err(|error| SyntaxError::Parse {
        message: error.to_string(),
        span: source_span(error.span()),
    })?;
    let mut outline = Outline {
        declarations: Vec::new(),
        counts: Counts::default(),
        depth: 1,
        max_nodes,
        max_depth,
        failure: None,
    };
    outline.visit_file(&file);
    match outline.failure {
        Some(error) => Err(error),
        None => Ok(RustSummary {
            declarations: outline.declarations,
            counts: outline.counts,
        }),
    }
}

struct Outline {
    declarations: Vec<Declaration>,
    counts: Counts,
    depth: usize,
    max_nodes: usize,
    max_depth: usize,
    failure: Option<SyntaxError>,
}

impl Outline {
    fn emit(&mut self, mut node: Declaration, nested: impl FnOnce(&mut Self)) {
        if self.failure.is_some() {
            return;
        }
        if self.depth > self.max_depth {
            self.failure = Some(SyntaxError::DepthLimit {
                limit: self.max_depth,
                span: node.span,
            });
            return;
        }
        if self.counts.total == self.max_nodes {
            self.failure = Some(SyntaxError::NodeLimit {
                limit: self.max_nodes,
                span: node.span,
            });
            return;
        }
        self.count(&node);
        let siblings = std::mem::take(&mut self.declarations);
        self.depth += 1;
        nested(self);
        self.depth -= 1;
        node.children = std::mem::replace(&mut self.declarations, siblings);
        self.declarations.push(node);
    }

    fn leaf(&mut self, kind: DeclarationKind, name: String, span: Span) {
        self.emit(Declaration::new(kind, name, span), |_| {});
    }

    fn count(&mut self, node: &Declaration) {
        self.counts.total += 1;
        let count = match node.kind {
            DeclarationKind::Module => &mut self.counts.modules,
            DeclarationKind::Function => &mut self.counts.free_functions,
            DeclarationKind::Trait => &mut self.counts.traits,
            DeclarationKind::Impl => {
                if node
                    .implementation
                    .as_ref()
                    .is_some_and(|details| details.trait_path.is_some())
                {
                    self.counts.trait_impls += 1;
                } else {
                    self.counts.inherent_impls += 1;
                }
                &mut self.counts.impl_blocks
            }
            DeclarationKind::TraitMethod => &mut self.counts.trait_methods,
            DeclarationKind::ImplMethod => &mut self.counts.impl_methods,
            DeclarationKind::Struct => &mut self.counts.structs,
            DeclarationKind::Enum => &mut self.counts.enums,
            DeclarationKind::Union => &mut self.counts.unions,
            DeclarationKind::TypeAlias => &mut self.counts.type_aliases,
            DeclarationKind::AssociatedType => &mut self.counts.associated_types,
            DeclarationKind::Constant => &mut self.counts.constants,
            DeclarationKind::Static => &mut self.counts.statics,
            DeclarationKind::Macro => &mut self.counts.macros,
            DeclarationKind::Variant => &mut self.counts.variants,
            DeclarationKind::Field => &mut self.counts.fields,
        };
        *count += 1;
    }

    fn fields(&mut self, fields: &syn::Fields) {
        for (index, field) in fields.iter().enumerate() {
            if self.failure.is_some() {
                break;
            }
            self.field(field, index);
        }
    }

    fn field(&mut self, field: &syn::Field, index: usize) {
        let name = field
            .ident
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| index.to_string());
        self.leaf(DeclarationKind::Field, name, field.span());
    }
}

impl<'ast> Visit<'ast> for Outline {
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
        // Deliberately do not delegate to the default expression/body visitor.
        match item {
            syn::Item::Mod(item) => self.visit_item_mod(item),
            syn::Item::Trait(item) => self.visit_item_trait(item),
            syn::Item::Impl(item) => self.visit_item_impl(item),
            syn::Item::Struct(item) => self.visit_item_struct(item),
            syn::Item::Enum(item) => self.visit_item_enum(item),
            syn::Item::Union(item) => self.visit_item_union(item),
            syn::Item::Fn(item) => self.leaf(
                DeclarationKind::Function,
                item.sig.ident.to_string(),
                item.span(),
            ),
            syn::Item::Type(item) => self.leaf(
                DeclarationKind::TypeAlias,
                item.ident.to_string(),
                item.span(),
            ),
            syn::Item::Const(item) => self.leaf(
                DeclarationKind::Constant,
                item.ident.to_string(),
                item.span(),
            ),
            syn::Item::Static(item) => {
                self.leaf(DeclarationKind::Static, item.ident.to_string(), item.span())
            }
            syn::Item::Macro(item) => {
                let name = item
                    .ident
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| item.mac.path.to_token_stream().to_string());
                self.leaf(DeclarationKind::Macro, name, item.span());
            }
            _ => {}
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        let mut node =
            Declaration::new(DeclarationKind::Module, item.ident.to_string(), item.span());
        node.module_inline = Some(item.content.is_some());
        self.emit(node, |outline| {
            if let Some((_, items)) = &item.content {
                for item in items {
                    if outline.failure.is_some() {
                        break;
                    }
                    outline.visit_item(item);
                }
            }
        });
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        let node = Declaration::new(DeclarationKind::Trait, item.ident.to_string(), item.span());
        self.emit(node, |outline| {
            for member in &item.items {
                if outline.failure.is_some() {
                    break;
                }
                outline.visit_trait_item(member);
            }
        });
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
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
        let mut node = Declaration::new(DeclarationKind::Impl, name, item.span());
        node.implementation = Some(Implementation {
            target,
            trait_path,
            negative,
            is_unsafe: item.unsafety.is_some(),
        });
        self.emit(node, |outline| {
            for member in &item.items {
                if outline.failure.is_some() {
                    break;
                }
                outline.visit_impl_item(member);
            }
        });
    }

    fn visit_trait_item(&mut self, item: &'ast syn::TraitItem) {
        if self.failure.is_some() {
            return;
        }
        match item {
            syn::TraitItem::Fn(item) => self.leaf(
                DeclarationKind::TraitMethod,
                item.sig.ident.to_string(),
                item.span(),
            ),
            syn::TraitItem::Type(item) => self.leaf(
                DeclarationKind::AssociatedType,
                item.ident.to_string(),
                item.span(),
            ),
            syn::TraitItem::Const(item) => self.leaf(
                DeclarationKind::Constant,
                item.ident.to_string(),
                item.span(),
            ),
            syn::TraitItem::Macro(item) => self.leaf(
                DeclarationKind::Macro,
                item.mac.path.to_token_stream().to_string(),
                item.span(),
            ),
            _ => {}
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if self.failure.is_some() {
            return;
        }
        match item {
            syn::ImplItem::Fn(item) => self.leaf(
                DeclarationKind::ImplMethod,
                item.sig.ident.to_string(),
                item.span(),
            ),
            syn::ImplItem::Type(item) => self.leaf(
                DeclarationKind::AssociatedType,
                item.ident.to_string(),
                item.span(),
            ),
            syn::ImplItem::Const(item) => self.leaf(
                DeclarationKind::Constant,
                item.ident.to_string(),
                item.span(),
            ),
            syn::ImplItem::Macro(item) => self.leaf(
                DeclarationKind::Macro,
                item.mac.path.to_token_stream().to_string(),
                item.span(),
            ),
            _ => {}
        }
    }

    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        let node = Declaration::new(DeclarationKind::Struct, item.ident.to_string(), item.span());
        self.emit(node, |outline| outline.fields(&item.fields));
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        let node = Declaration::new(DeclarationKind::Enum, item.ident.to_string(), item.span());
        self.emit(node, |outline| {
            for variant in &item.variants {
                if outline.failure.is_some() {
                    break;
                }
                outline.visit_variant(variant);
            }
        });
    }

    fn visit_item_union(&mut self, item: &'ast syn::ItemUnion) {
        let node = Declaration::new(DeclarationKind::Union, item.ident.to_string(), item.span());
        self.emit(node, |outline| {
            for (index, field) in item.fields.named.iter().enumerate() {
                if outline.failure.is_some() {
                    break;
                }
                outline.field(field, index);
            }
        });
    }

    fn visit_variant(&mut self, variant: &'ast syn::Variant) {
        let node = Declaration::new(
            DeclarationKind::Variant,
            variant.ident.to_string(),
            variant.span(),
        );
        self.emit(node, |outline| outline.fields(&variant.fields));
    }
}
