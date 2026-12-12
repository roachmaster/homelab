use super::args::{non_empty_path, MacroArgs};
use super::workspace::{read_utf8, template_workspace};
use crate::yaml;
use forge_template::TemplateError;
use proc_macro2::{Span, TokenStream};
use quote::quote;
use std::path::PathBuf;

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

    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| {
        (
            args.data_path.span(),
            "missing CARGO_MANIFEST_DIR".to_owned(),
        )
    })?;
    let workspace =
        template_workspace(&PathBuf::from(manifest)).map_err(|msg| (args.data_path.span(), msg))?;
    let root = workspace.root;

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
    let track_index = workspace
        .index
        .map(|path| quote! { const _: &[u8] = include_bytes!(#path); });
    Ok(quote! {
        #track_index
        const _: [&[u8]; 3] = [
            include_bytes!(#data_abs),
            include_bytes!(#template_abs),
            include_bytes!(#schema_abs),
        ];
        #tokens
    })
}
