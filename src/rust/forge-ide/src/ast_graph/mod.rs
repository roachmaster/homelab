//! Pure bounded Rust AST graph extraction and injected-I/O workspace scan.
//!
//! Keeps `ProjectReport` (`ide.inspect@1`) untouched while exposing richer
//! declaration visibility, attributes, flattened `use`/`pub use` imports,
//! out-of-line `mod` targets, `include!` file links, and bounded symbol
//! references for dependency-graph and reachability analysis.

mod extractor;
mod model;
mod scan;
mod syntax_helpers;

pub use model::{
    AstAttrs, AstDecl, AstFile, AstFileStatus, AstFileSyntax, AstGraphLimits, AstGraphReport,
    AstImport, AstInlineAncestor, AstModuleLink, AstVisibility, UnsupportedPath,
};
pub use scan::{AstGraphRequest, AstGraphTask};
pub use syntax_helpers::analyze_file;
