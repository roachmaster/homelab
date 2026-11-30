//! Pure bounded Rust AST graph extraction and injected-I/O workspace scan.
//!
//! Keeps `ProjectReport` (`ide.inspect@1`) untouched while exposing richer
//! declaration visibility, attributes, flattened `use`/`pub use` imports,
//! out-of-line `mod` targets, `include!` file links, and bounded symbol
//! references for dependency-graph and reachability analysis.
use crate::{
    model::Name,
    syntax::{DeclarationKind, Implementation, SourceSpan, SyntaxError, MAX_DECLARATION_DEPTH},
    task::InspectError,
};
use std::{ffi::OsString, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AstGraphLimits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub max_file_bytes: usize,
    pub max_total_bytes: usize,
    pub max_declarations_per_file: usize,
    pub max_syntax_depth: usize,
    pub max_imports_per_file: usize,
    pub max_references_per_decl: usize,
    pub max_references_per_file: usize,
}

impl Default for AstGraphLimits {
    fn default() -> Self {
        Self {
            max_entries: 20_000,
            max_depth: 32,
            max_file_bytes: 1024 * 1024,
            max_total_bytes: 64 * 1024 * 1024,
            max_declarations_per_file: 20_000,
            max_syntax_depth: 32,
            max_imports_per_file: 4_096,
            max_references_per_decl: 2_048,
            max_references_per_file: 8_192,
        }
    }
}

impl AstGraphLimits {
    pub fn validate(&self) -> Result<(), InspectError> {
        if self.max_entries == 0
            || self.max_entries > 100_000
            || self.max_depth == 0
            || self.max_depth > 64
            || self.max_file_bytes == 0
            || self.max_file_bytes > 4 * 1024 * 1024
            || self.max_total_bytes == 0
            || self.max_total_bytes > 256 * 1024 * 1024
            || self.max_declarations_per_file == 0
            || self.max_declarations_per_file > 100_000
            || self.max_syntax_depth == 0
            || self.max_syntax_depth > MAX_DECLARATION_DEPTH
            || self.max_imports_per_file == 0
            || self.max_imports_per_file > 50_000
            || self.max_references_per_decl == 0
            || self.max_references_per_decl > 8_192
            || self.max_references_per_file == 0
            || self.max_references_per_file > 65_536
        {
            return Err(InspectError::Configuration(
                "ast graph limits must be positive and within documented hard ceilings",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
#[cfg_attr(feature = "yaml", serde(rename_all = "snake_case"))]
pub enum AstVisibility {
    Pub,
    PubCrate,
    PubSuper,
    PubIn,
    Private,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct AstAttrs {
    pub cfg: Vec<String>,
    pub is_test: bool,
    pub allow_dead_code: bool,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Option::is_none"))]
    pub path_override: Option<String>,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Vec::is_empty"))]
    pub cfg_path_overrides: Vec<String>,
    pub exported: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct AstInlineAncestor {
    pub name: String,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Option::is_none"))]
    pub path_override: Option<String>,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Vec::is_empty"))]
    pub cfg_path_overrides: Vec<String>,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Vec::is_empty"))]
    pub cfg: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct AstImport {
    pub path: String,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Option::is_none"))]
    pub alias: Option<String>,
    pub reexport: bool,
    pub extern_crate: bool,
    pub visibility: AstVisibility,
    pub span: SourceSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct AstModuleLink {
    pub name: String,
    pub inline: bool,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Option::is_none"))]
    pub path_override: Option<String>,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Vec::is_empty"))]
    pub inline_ancestors: Vec<AstInlineAncestor>,
    pub visibility: AstVisibility,
    pub attrs: AstAttrs,
    pub span: SourceSpan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct AstDecl {
    pub kind: DeclarationKind,
    pub name: String,
    pub visibility: AstVisibility,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Option::is_none"))]
    pub visibility_path: Option<String>,
    pub span: SourceSpan,
    pub attrs: AstAttrs,
    pub references: Vec<String>,
    pub children: Vec<AstDecl>,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Option::is_none"))]
    pub implementation: Option<Implementation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct AstFileSyntax {
    pub imports: Vec<AstImport>,
    pub modules: Vec<AstModuleLink>,
    pub includes: Vec<String>,
    pub declarations: Vec<AstDecl>,
    pub file_references: Vec<String>,
    pub imports_truncated: bool,
    pub references_truncated: bool,
    pub has_item_macros: bool,
    pub has_dynamic_include: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
#[cfg_attr(feature = "yaml", serde(tag = "status", rename_all = "snake_case"))]
pub enum AstFileStatus {
    Parsed,
    SyntaxUnavailable { error: SyntaxError },
    Binary,
    TooLarge,
    Unreadable { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct AstFile {
    pub path: String,
    pub sha256: String,
    pub lines: usize,
    pub status: AstFileStatus,
    pub imports: Vec<AstImport>,
    pub modules: Vec<AstModuleLink>,
    pub includes: Vec<String>,
    pub declarations: Vec<AstDecl>,
    pub file_references: Vec<String>,
    pub imports_truncated: bool,
    pub references_truncated: bool,
    pub has_item_macros: bool,
    pub has_dynamic_include: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct UnsupportedPath {
    pub components: Vec<Name>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
pub struct AstGraphReport {
    pub format_version: u32,
    pub complete: bool,
    pub entries_scanned: usize,
    pub rust_files: usize,
    pub bytes_read: usize,
    pub files: Vec<AstFile>,
    #[cfg_attr(feature = "yaml", serde(skip_serializing_if = "Vec::is_empty"))]
    pub unsupported_paths: Vec<UnsupportedPath>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AstGraphRequest {
    Workspace,
}

pub struct AstGraphTask<C> {
    pub(super) client: C,
    pub(super) limits: AstGraphLimits,
    pub(super) excluded: Vec<OsString>,
}

impl<C> AstGraphTask<C> {
    pub fn new(
        client: C,
        limits: AstGraphLimits,
        excluded: Vec<OsString>,
    ) -> Result<Self, InspectError> {
        limits.validate()?;
        if excluded.len() > 128
            || excluded.iter().any(|name| {
                name.is_empty()
                    || Path::new(name).components().count() != 1
                    || !matches!(
                        Path::new(name).components().next(),
                        Some(std::path::Component::Normal(_))
                    )
            })
        {
            return Err(InspectError::Configuration(
                "exclusions must be at most 128 single native names",
            ));
        }
        Ok(Self {
            client,
            limits,
            excluded,
        })
    }
}

impl AstFile {
    fn empty(path: String, sha256: String, lines: usize, status: AstFileStatus) -> Self {
        Self {
            path,
            sha256,
            lines,
            status,
            imports: Vec::new(),
            modules: Vec::new(),
            includes: Vec::new(),
            declarations: Vec::new(),
            file_references: Vec::new(),
            imports_truncated: false,
            references_truncated: false,
            has_item_macros: false,
            has_dynamic_include: false,
        }
    }
}

mod extractor;
mod scan;
mod syntax_helpers;

pub use syntax_helpers::analyze_file;
