//! `syn`-based Rust workspace parser and module/import/item graph builder
//! (replaces the pure-Python `rust_ast.py`).

mod graph;
mod parser;

pub use graph::build_workspace_graph;
pub use parser::parse_rust_source;

use serde::Serialize;
use std::collections::BTreeMap;

pub const STD_ROOTS: [&str; 3] = ["std", "core", "alloc"];
pub(super) const SKIP_DIRS: [&str; 4] = ["target", ".git", "node_modules", "__pycache__"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportDecl {
    pub path: Vec<String>,
    pub alias: Option<String>,
    pub glob: bool,
    pub is_self: bool,
    pub visibility: String,
    pub line: usize,
    pub cfg: Option<String>,
    pub local: bool,
    pub kind: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ItemDecl {
    pub kind: String,
    pub name: String,
    pub visibility: String,
    pub line: usize,
    pub end_line: usize,
    pub cfg: Option<String>,
    pub macro_export: bool,
    pub proc_macro: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_mangle: bool,
    pub in_inline_mod: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImplMethodDecl {
    pub name: String,
    pub visibility: String,
    pub line: usize,
    pub end_line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImplDecl {
    pub target: String,
    pub trait_name: Option<String>,
    pub line: usize,
    pub end_line: usize,
    pub methods: Vec<ImplMethodDecl>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModDeclInfo {
    pub name: String,
    pub declared: String,
    pub visibility: String,
    pub line: usize,
    pub cfg: Option<String>,
    pub path_override: Option<String>,
    pub inline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MacroCallInfo {
    pub name: String,
    pub first_ident: Option<String>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ParseErrorInfo {
    pub file: String,
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MissingModuleInfo {
    pub module: String,
    pub name: String,
    pub file: String,
    pub line: usize,
    pub cfg: Option<String>,
}

/// Parsed single-file AST summary.
#[derive(Clone, Debug, Default)]
pub struct ParsedFile {
    pub file: String,
    pub line_count: usize,
    pub items: Vec<ItemDecl>,
    pub impls: Vec<ImplDecl>,
    pub imports: Vec<ImportDecl>,
    pub mods: Vec<ModDeclInfo>,
    pub macros: Vec<MacroCallInfo>,
    pub includes: Vec<String>,
    pub inline_modules: Vec<InlineModuleParsed>,
    pub errors: Vec<ParseErrorInfo>,
}

/// Nested inline `mod foo { ... }` extracted recursively during single-file parse.
#[derive(Clone, Debug)]
pub struct InlineModuleParsed {
    pub name: String,
    pub visibility: String,
    pub line: usize,
    pub end_line: usize,
    pub cfg: Option<String>,
    pub path_override: Option<String>,
    pub body: ParsedFile,
}

/// Resolved module node in the workspace graph.
#[derive(Clone, Debug, Serialize)]
pub struct ModuleInfo {
    pub path: String,
    pub crate_name: String,
    pub root: String,
    pub file: String,
    pub line_count: usize,
    pub items: Vec<ItemDecl>,
    pub impls: Vec<ImplDecl>,
    pub imports: Vec<ImportDecl>,
    pub mods: Vec<ModDeclInfo>,
    pub macros: Vec<MacroCallInfo>,
}

/// Complete workspace Rust module graph.
#[derive(Clone, Debug, Default, Serialize)]
pub struct WorkspaceGraph {
    pub crates: Vec<String>,
    pub modules: BTreeMap<String, ModuleInfo>,
    pub file_lines: BTreeMap<String, usize>,
    pub missing_modules: Vec<MissingModuleInfo>,
    pub orphans: Vec<String>,
    pub errors: Vec<ParseErrorInfo>,
}

#[cfg(test)]
mod tests;
