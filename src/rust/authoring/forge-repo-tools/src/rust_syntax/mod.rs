//! `syn`-based Rust workspace parser and module/import/item graph builder
//! (replaces the pure-Python `rust_ast.py`).

mod graph;
mod model;
mod parser;

pub use graph::build_workspace_graph;
pub(crate) use graph::{module_dir_of_file, normalize_path, resolve_mod_file};
pub(super) use model::SKIP_DIRS;
pub use model::{
    ImplDecl, ImplMethodDecl, ImportDecl, InlineModuleParsed, ItemDecl, MacroCallInfo,
    MissingModuleInfo, ModDeclInfo, ModuleInfo, ParseErrorInfo, ParsedFile, WorkspaceGraph,
    STD_ROOTS,
};
pub use parser::parse_rust_source;

#[cfg(test)]
mod tests;
