//! Finds raw Tokio PostgreSQL connection sites using the repository filesystem port.

use crate::{RepoFsRequest, RepoFsResponse, RepoToolError};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Expr, Path as RustPath, UseTree};

/// Location of a raw PostgreSQL dial, including fixture and transport sites.
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct PostgresConnectionSite {
    pub file: String,
    pub line: usize,
}

/// Scan the Tokio PostgreSQL dial forms used in the Rust workspace.
///
/// The audit recognizes driver function calls and configuration receivers using
/// the driver's `NoTls` connector. The result includes the driver implementation
/// and fixtures so reviewers can account for every raw dial.
pub fn audit_postgres_connections<F>(
    fs: &F,
    rust_root: &Path,
) -> Result<Vec<PostgresConnectionSite>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let RepoFsResponse::Paths(paths) = fs.execute(RepoFsRequest::WalkFiles {
        root: rust_root.to_path_buf(),
        skip_dirs: vec!["target".into(), ".git".into(), "node_modules".into()],
    })?
    else {
        return Err(RepoToolError::Io("unexpected WalkFiles response".into()));
    };
    let mut sites = BTreeSet::new();
    let mut files_scanned = 0;
    for path in paths {
        let Ok(relative) = path.strip_prefix(rust_root) else {
            continue;
        };
        if relative.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        files_scanned += 1;
        let file = relative.to_string_lossy().replace('\\', "/");
        let RepoFsResponse::Bytes(bytes) = fs.execute(RepoFsRequest::ReadBytes(path))? else {
            return Err(RepoToolError::Io("unexpected ReadBytes response".into()));
        };
        let text = String::from_utf8_lossy(&bytes);
        if !text.contains("tokio_postgres") {
            continue;
        }
        let syntax = syn::parse_file(&text)
            .map_err(|err| RepoToolError::Violation(format!("cannot scan {file}: {err}")))?;
        let mut imports = DriverImports::default();
        imports.visit_file(&syntax);
        let mut calls = ConnectionCalls {
            imports,
            lines: Vec::new(),
        };
        calls.visit_file(&syntax);
        sites.extend(calls.lines.into_iter().map(|line| PostgresConnectionSite {
            file: file.clone(),
            line,
        }));
    }
    if files_scanned == 0 {
        return Err(RepoToolError::Violation(format!(
            "vacuous PostgreSQL audit: no Rust files under {}",
            rust_root.display()
        )));
    }
    Ok(sites.into_iter().collect())
}

#[derive(Default)]
struct DriverImports {
    modules: BTreeSet<String>,
    no_tls: BTreeSet<String>,
    connect: BTreeSet<String>,
}

impl DriverImports {
    fn record_use(&mut self, tree: &UseTree, driver: bool) {
        match tree {
            UseTree::Path(path) => {
                self.record_use(&path.tree, driver || path.ident == "tokio_postgres");
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.record_use(item, driver);
                }
            }
            UseTree::Name(name) if driver => {
                self.record_binding(&name.ident, &name.ident);
            }
            UseTree::Rename(rename) if driver || rename.ident == "tokio_postgres" => {
                self.record_binding(&rename.ident, &rename.rename);
            }
            UseTree::Glob(_) if driver => {
                self.no_tls.insert("NoTls".into());
                self.connect.insert("connect".into());
            }
            _ => {}
        }
    }

    fn record_binding(&mut self, item: &syn::Ident, local: &syn::Ident) {
        match item.to_string().as_str() {
            "tokio_postgres" | "self" => &mut self.modules,
            "NoTls" => &mut self.no_tls,
            "connect" => &mut self.connect,
            _ => return,
        }
        .insert(local.to_string());
    }

    fn matches(&self, path: &RustPath, name: &str, aliases: &BTreeSet<String>) -> bool {
        let Some(first) = path.segments.first() else {
            return false;
        };
        if path.segments.len() == 1 {
            return aliases.contains(&first.ident.to_string());
        }
        (first.ident == "tokio_postgres" || self.modules.contains(&first.ident.to_string()))
            && path.segments.last().is_some_and(|last| last.ident == name)
    }
}

impl<'ast> Visit<'ast> for DriverImports {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.record_use(&item.tree, false);
    }
}

struct ConnectionCalls {
    imports: DriverImports,
    lines: Vec<usize>,
}

impl<'ast> Visit<'ast> for ConnectionCalls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(function) = call.func.as_ref() {
            if self
                .imports
                .matches(&function.path, "connect", &self.imports.connect)
            {
                self.lines.push(function.path.span().start().line);
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if (call.method == "connect" || call.method == "connect_raw")
            && call.args.iter().any(|arg| {
                matches!(arg, Expr::Path(path) if self.imports.matches(&path.path, "NoTls", &self.imports.no_tls))
            })
        {
            self.lines.push(call.method.span().start().line);
        }
        visit::visit_expr_method_call(self, call);
    }
}

#[cfg(test)]
#[path = "audit_postgres_test.rs"]
mod tests;
