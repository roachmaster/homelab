use crate::yaml;
use forge_template::TemplateError;
use proc_macro2::{Span, TokenStream};
use quote::quote;
use std::path::{Path, PathBuf};
use syn::parse::{Parse, ParseStream};

struct MacroArgs {
    data_path: syn::LitStr,
    template_path: syn::LitStr,
    schema_path: syn::LitStr,
}

impl Parse for MacroArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let data_path: syn::LitStr = input.parse().map_err(|e| {
            syn::Error::new(
                e.span(),
                format!(
                    "expected 3 string literal arguments (data_path, template_path, schema_path); argument 1 must be a string literal: {e}"
                ),
            )
        })?;
        let _: syn::Token![,] = input.parse().map_err(|_| {
            syn::Error::new(
                input.span(),
                "expected 3 string literal arguments (data_path, template_path, schema_path); found fewer than 3 arguments",
            )
        })?;
        let template_path: syn::LitStr = input.parse().map_err(|e| {
            syn::Error::new(
                e.span(),
                format!("expected string literal for argument 2 (template_path): {e}"),
            )
        })?;
        let _: syn::Token![,] = input.parse().map_err(|_| {
            syn::Error::new(
                input.span(),
                "expected 3 string literal arguments (data_path, template_path, schema_path); found fewer than 3 arguments",
            )
        })?;
        let schema_path: syn::LitStr = input.parse().map_err(|e| {
            syn::Error::new(
                e.span(),
                format!("expected string literal for argument 3 (schema_path): {e}"),
            )
        })?;
        if input.peek(syn::Token![,]) {
            let _comma: syn::Token![,] = input.parse()?;
            if !input.is_empty() {
                return Err(syn::Error::new(
                    input.span(),
                    "expected exactly 3 string literal arguments (data_path, template_path, schema_path); found extra argument",
                ));
            }
        } else if !input.is_empty() {
            return Err(syn::Error::new(
                input.span(),
                "expected exactly 3 string literal arguments (data_path, template_path, schema_path)",
            ));
        }
        Ok(Self {
            data_path,
            template_path,
            schema_path,
        })
    }
}

pub(crate) fn render_template(input: TokenStream) -> TokenStream {
    match expand(input) {
        Ok(tokens) => tokens,
        Err((span, message)) => syn::Error::new(span, message).to_compile_error(),
    }
}

fn expand(input: TokenStream) -> Result<TokenStream, (Span, String)> {
    let args: MacroArgs = syn::parse2(input).map_err(|e| (e.span(), e.to_string()))?;

    let data_rel = non_empty_path(&args.data_path)?;
    let template_rel = non_empty_path(&args.template_path)?;
    let schema_rel = non_empty_path(&args.schema_path)?;

    let root = find_workspace_root().map_err(|msg| (args.data_path.span(), msg))?;

    let (data_abs, data_src) = read_utf8(&root, &data_rel, args.data_path.span())?;
    let (template_abs, template_src) = read_utf8(&root, &template_rel, args.template_path.span())?;
    let (schema_abs, schema_src) = read_utf8(&root, &schema_rel, args.schema_path.span())?;

    let value =
        yaml::parse_value(&data_src, &data_rel).map_err(|msg| (args.data_path.span(), msg))?;
    let schema = yaml::parse_schema(&schema_src, &schema_rel)
        .map_err(|msg| (args.schema_path.span(), msg))?;

    let rendered =
        forge_template::render(&template_src, &value, &schema).map_err(|err| match &err {
            TemplateError::Schema { .. } => (
                args.data_path.span(),
                format!("{data_rel} (validated against {schema_rel}): {err}"),
            ),
            TemplateError::Syntax { .. }
            | TemplateError::UnknownPath(_)
            | TemplateError::CompositeInterpolation(_)
            | TemplateError::Method { .. } => {
                (args.template_path.span(), format!("{template_rel}: {err}"))
            }
            TemplateError::Configuration(_) | TemplateError::Limit(_) => (
                args.template_path.span(),
                format!("{template_rel} ({data_rel}, {schema_rel}): {err}"),
            ),
        })?;

    let tokens: TokenStream = rendered.parse().map_err(|err| {
        (
            args.template_path.span(),
            format!("{template_rel}: rendered output is not valid Rust tokens: {err}"),
        )
    })?;

    if let Err(err) = syn::parse2::<syn::File>(tokens.clone()) {
        return Err((
            args.template_path.span(),
            format!("{template_rel}: rendered output is not valid Rust syntax: {err}"),
        ));
    }

    // Track the three input files for incremental rebuilds on stable Rust
    // (`proc_macro::tracked::path` is gated behind unstable `proc_macro_tracked_path`).
    Ok(quote! {
        const _: [&[u8]; 3] = [
            include_bytes!(#data_abs),
            include_bytes!(#template_abs),
            include_bytes!(#schema_abs),
        ];
        #tokens
    })
}

fn non_empty_path(lit: &syn::LitStr) -> Result<String, (Span, String)> {
    let val = lit.value();
    if val.trim().is_empty() {
        return Err((
            lit.span(),
            "template input path argument must not be empty".to_string(),
        ));
    }
    Ok(val)
}

fn read_utf8(root: &Path, rel: &str, span: Span) -> Result<(String, String), (Span, String)> {
    let full = root.join(rel);
    let abs = full
        .to_str()
        .ok_or_else(|| (span, format!("{rel}: resolved path is not valid UTF-8")))?;
    let contents = std::fs::read_to_string(&full)
        .map_err(|e| (span, format!("{rel}: failed to read file: {e}")))?;
    Ok((abs.to_string(), contents))
}

fn find_workspace_root() -> Result<PathBuf, String> {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .map_err(|e| format!("failed to read CARGO_MANIFEST_DIR: {e}"))?;
    let mut cur = Some(Path::new(&manifest_dir));
    while let Some(dir) = cur {
        let cargo_toml = dir.join("Cargo.toml");
        if cargo_toml.is_file() {
            let contents = std::fs::read_to_string(&cargo_toml)
                .map_err(|e| format!("{}: failed to read: {e}", cargo_toml.display()))?;
            if has_workspace_table(&contents) {
                return Ok(dir.to_path_buf());
            }
        }
        cur = dir.parent();
    }
    Err(format!(
        "could not locate workspace Cargo.toml with [workspace] above CARGO_MANIFEST_DIR ({manifest_dir})"
    ))
}

fn has_workspace_table(toml: &str) -> bool {
    toml.lines().any(|raw| {
        let line = raw.trim();
        line == "[workspace]" || line.starts_with("[workspace.")
    })
}
