//! Track repository files embedded across package boundaries by the Rust compiler.
use super::{is_file, read_bytes, sha256_hex};
use crate::{
    error::RepoToolError,
    ports::{RepoFsRequest, RepoFsResponse},
};
use forge_core::io_client::IoClient;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};
use syn::{parse::Parser, punctuated::Punctuated, Expr, ExprLit, Lit, Token};

/// Resolve literal paths plus the common concat!(env!("CARGO_MANIFEST_DIR"), "...") form.
/// Generated OUT_DIR inputs belong to the package's build script.
fn literal_path(expr: &Expr, package: &Path) -> Option<String> {
    match expr {
        Expr::Lit(ExprLit {
            lit: Lit::Str(lit), ..
        }) => Some(lit.value()),
        Expr::Macro(m) if m.mac.path.is_ident("concat") => {
            Punctuated::<Expr, Token![,]>::parse_terminated
                .parse2(m.mac.tokens.clone())
                .ok()?
                .iter()
                .map(|e| literal_path(e, package))
                .collect()
        }
        Expr::Macro(m)
            if m.mac.path.is_ident("env")
                && syn::parse2::<syn::LitStr>(m.mac.tokens.clone())
                    .ok()?
                    .value()
                    == "CARGO_MANIFEST_DIR" =>
        {
            Some(package.to_str()?.into())
        }
        _ => None,
    }
}

fn includes(tokens: TokenStream, package: &Path, shared: &Path, found: &mut Vec<String>) {
    let tokens: Vec<_> = tokens.into_iter().collect();
    for window in tokens.windows(3) {
        if let [TokenTree::Ident(id), TokenTree::Punct(bang), TokenTree::Group(args)] = window {
            if bang.as_char() == '!' && id == "render_template" {
                if let Ok(inputs) =
                    Punctuated::<syn::LitStr, Token![,]>::parse_terminated.parse2(args.stream())
                {
                    if inputs.len() == 3 {
                        found.extend(inputs.iter().map(|input| {
                            shared.join(input.value()).to_string_lossy().into_owned()
                        }));
                    }
                }
            }
            if bang.as_char() == '!'
                && matches!(
                    id.to_string().as_str(),
                    "include" | "include_str" | "include_bytes"
                )
            {
                if let Ok(args) =
                    Punctuated::<Expr, Token![,]>::parse_terminated.parse2(args.stream())
                {
                    if args.len() == 1 {
                        if let Some(path) = args.first().and_then(|arg| literal_path(arg, package))
                        {
                            found.push(path);
                        }
                    }
                }
            }
        }
    }
    for pair in tokens.windows(2) {
        if let [TokenTree::Punct(hash), TokenTree::Group(attr)] = pair {
            if hash.as_char() == '#' && attr.delimiter() == Delimiter::Bracket {
                if let Ok(syn::Meta::NameValue(meta)) = syn::parse2::<syn::Meta>(attr.stream()) {
                    if meta.path.is_ident("path") {
                        if let Some(path) = literal_path(&meta.value, package) {
                            found.push(path);
                        }
                    }
                }
            }
        }
    }
    for token in tokens {
        if let TokenTree::Group(group) = token {
            includes(group.stream(), package, shared, found);
        }
    }
}

/// Lexical paths keep simulated filesystems and retained worktrees independent of the host cwd.
fn normalize(path: &Path) -> Option<PathBuf> {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                if !result.pop() {
                    return None;
                }
            }
            Component::CurDir => (),
            _ => result.push(component.as_os_str()),
        }
    }
    Some(result)
}

// A consumer fixture may declare a nearer, independent workspace and resolve its own templates.
fn template_root<F>(
    fs: &F,
    source: &Path,
    package: &Path,
    shipping: &Path,
) -> Result<PathBuf, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    for dir in source
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .take_while(|dir| *dir != package)
    {
        let manifest = dir.join("Cargo.toml");
        if is_file(fs, &manifest)? {
            let bytes = read_bytes(fs, &manifest)?;
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| RepoToolError::Parse(format!("{}: {e}", manifest.display())))?;
            let doc: toml::Table = toml::from_str(text)
                .map_err(|e| RepoToolError::Parse(format!("{}: {e}", manifest.display())))?;
            if doc.contains_key("workspace") {
                return Ok(dir.to_owned());
            }
        }
    }
    Ok(shipping.to_owned())
}

pub(super) fn add<F>(fs: &F, root: &Path, graph: &mut Value) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let mut digests = BTreeMap::new();
    let shipping = root.join("src/rust");
    for module in graph["modules"]
        .as_array_mut()
        .ok_or_else(|| RepoToolError::Parse("missing Rust module inventory".into()))?
        .iter_mut()
        .filter(|m| m["kind"] == "rust_crate")
    {
        let package = root.join(
            module["path"]
                .as_str()
                .ok_or_else(|| RepoToolError::Parse("missing Cargo package path".into()))?,
        );
        let RepoFsResponse::Paths(files) = fs.execute(RepoFsRequest::WalkFiles {
            root: package.clone(),
            skip_dirs: vec![".git".into(), "target".into()],
        })?
        else {
            return Err(RepoToolError::Io(
                "unexpected source inventory response".into(),
            ));
        };
        let mut embeds = BTreeSet::new();
        for file in files
            .iter()
            .filter(|f| f.extension().is_some_and(|ext| ext == "rs"))
        {
            let bytes = read_bytes(fs, file)?;
            let source = std::str::from_utf8(&bytes)
                .map_err(|e| RepoToolError::Parse(format!("{}: {e}", file.display())))?;
            if !source.contains("include")
                && !source.contains("path")
                && !source.contains("render_template")
            {
                continue;
            }
            let tokens = source.parse::<TokenStream>().map_err(|e| {
                RepoToolError::Parse(format!(
                    "cannot index compiler inputs of {}: {e}",
                    file.display()
                ))
            })?;
            let mut paths = Vec::new();
            let shared = if source.contains("render_template") {
                template_root(fs, file, &package, &shipping)?
            } else {
                shipping.clone()
            };
            includes(tokens, &package, &shared, &mut paths);
            for target in paths {
                if let Some(path) = normalize(&file.parent().unwrap().join(target)) {
                    if !path.starts_with(&package) {
                        if let Ok(relative) = path.strip_prefix(root) {
                            let key = relative.to_string_lossy().into_owned();
                            if !digests.contains_key(&key) && is_file(fs, &path)? {
                                digests.insert(key.clone(), sha256_hex(&read_bytes(fs, &path)?));
                            }
                            embeds.insert(key);
                        }
                    }
                }
            }
        }
        module["embedded_repository_inputs"] = json!(embeds);
    }
    graph["embedded_input_digests"] = json!(digests);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiler_inputs_distinguish_real_literals_from_docs_and_generated_files() {
        let code = r##"
            /// include_str!("ignored.md")
            #[doc = "include_bytes!(ignored)"]
            #[path = "../fixtures/shared.rs"]
            mod shared;
            fn compiled() {
                let _ = wrapper!(include_bytes!(r#"../data.bin"#));
                let _ = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/manual.md"));
                let _ = include!(concat!(env!("OUT_DIR"), "/generated.rs"));
            }
        "##;
        let mut paths = vec![];
        includes(
            code.parse().unwrap(),
            Path::new("/fixture/crate"),
            Path::new("/fixture"),
            &mut paths,
        );
        paths.sort();
        assert_eq!(
            paths,
            [
                "../data.bin",
                "../fixtures/shared.rs",
                "/fixture/crate/manual.md"
            ]
        );
        assert_eq!(
            normalize(Path::new("/repo/crate/src/../../docs/help")),
            Some("/repo/docs/help".into())
        );
        assert_eq!(normalize(Path::new("/../docs")), None);
    }
}
