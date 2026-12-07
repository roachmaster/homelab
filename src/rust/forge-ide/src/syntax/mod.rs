//! Pure declaration outlines from a real Rust syntax tree, not keyword matching.
//!
//! An iterative preflight of proc-macro2's real token trees limits token count
//! and delimiter nesting before `syn` parses the source. The outline visitor then
//! bounds reported declaration nodes/depth. This is defense in depth, not a bound
//! on every recursive expression/type grammar path, CPU time or all allocations.
//! The caller must separately limit source bytes and use trusted local source;
//! this synchronous API is not a malicious-input sandbox or preemptible parser.
//! No files are loaded, modules resolved, macros expanded or cfg evaluated.
//!
//! Function/default-method bodies and expressions are deliberately not outlined,
//! including declarations inside them. Imports, extern blocks/crate declarations,
//! trait aliases, attributes and generic parameters are not separate nodes. This
//! is a selected declaration summary, not a full AST, symbol index or type checker.

mod error;
mod model;
mod outline;
mod preflight;

pub use error::SyntaxError;
pub(crate) use model::source_span;
pub use model::{
    Counts, Declaration, DeclarationKind, Implementation, Position, RustSummary, SourceSpan,
    MAX_DECLARATION_DEPTH,
};
pub use outline::analyze;
pub(crate) use preflight::preflight;
pub use preflight::MAX_SOURCE_TOKENS;
