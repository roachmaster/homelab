use proc_macro2::Span;

/// Independent ceiling for the recursive declaration visitor. Callers may impose
/// a lower maximum. This does not constrain recursion performed by `syn` first.
pub const MAX_DECLARATION_DEPTH: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct RustSummary {
    /// Source-order roots; nested declarations remain with their owning node.
    pub declarations: Vec<Declaration>,
    pub counts: Counts,
}

/// Counts cover only emitted outline nodes. `total` includes fields and variants.
/// Trait/impl methods never increment `free_functions`; `impl_blocks` is the sum
/// of `trait_impls` and `inherent_impls`. Associated constants count as constants.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct Counts {
    pub total: usize,
    pub modules: usize,
    pub free_functions: usize,
    pub traits: usize,
    pub impl_blocks: usize,
    pub trait_impls: usize,
    pub inherent_impls: usize,
    pub trait_methods: usize,
    pub impl_methods: usize,
    pub structs: usize,
    pub enums: usize,
    pub unions: usize,
    pub type_aliases: usize,
    pub associated_types: usize,
    pub constants: usize,
    pub statics: usize,
    pub macros: usize,
    pub variants: usize,
    pub fields: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
#[cfg_attr(feature = "yaml", serde(rename_all = "snake_case"))]
pub enum DeclarationKind {
    Module,
    Function,
    Trait,
    Impl,
    TraitMethod,
    ImplMethod,
    Struct,
    Enum,
    Union,
    TypeAlias,
    AssociatedType,
    Constant,
    Static,
    Macro,
    Variant,
    Field,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct Declaration {
    pub kind: DeclarationKind,
    /// Authored identifier (including an `r#` prefix when present). Tuple fields
    /// use zero-based positions. Impls use a descriptive target/trait label, not a
    /// resolved symbol ID; macro invocations use their unexpanded path.
    pub name: String,
    /// The full declaration's parsed token span, including attributes/body where
    /// present. Whitespace/comments outside those tokens are not included.
    pub span: SourceSpan,
    pub children: Vec<Declaration>,
    /// `Some(false)` is `mod name;`; its external file is not loaded here.
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Option::is_none"))]
    pub module_inline: Option<bool>,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Option::is_none"))]
    pub implementation: Option<Implementation>,
}

/// Token-normalized type/path spelling, not source formatting or type resolution.
/// Authored const-generic literals/expressions can appear in these strings; this
/// report is not a source-redaction or confidential-data filtering boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct Implementation {
    pub target: String,
    pub trait_path: Option<String>,
    pub negative: bool,
    pub is_unsafe: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct Position {
    /// One-based source line.
    pub line: usize,
    /// Zero-based Unicode character column, matching proc-macro2 span locations;
    /// not a byte offset, grapheme count, tab-expanded or visual display column.
    pub column: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct SourceSpan {
    pub start: Position,
    /// Exclusive end position. EOF diagnostics may have an empty span.
    pub end: Position,
}

pub(crate) fn source_span(span: Span) -> SourceSpan {
    let start = span.start();
    let end = span.end();
    SourceSpan {
        start: Position {
            line: start.line,
            column: start.column,
        },
        end: Position {
            line: end.line,
            column: end.column,
        },
    }
}

impl Declaration {
    pub(super) fn new(kind: DeclarationKind, name: String, span: Span) -> Self {
        Self {
            kind,
            name,
            span: source_span(span),
            children: Vec::new(),
            module_inline: None,
            implementation: None,
        }
    }
}
