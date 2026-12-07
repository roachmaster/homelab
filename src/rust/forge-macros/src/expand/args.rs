use proc_macro2::Span;
use syn::parse::{Parse, ParseStream};

pub(super) struct MacroArgs {
    pub(super) data_path: syn::LitStr,
    pub(super) template_path: syn::LitStr,
    pub(super) schema_path: syn::LitStr,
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

pub(super) fn non_empty_path(lit: &syn::LitStr) -> Result<String, (Span, String)> {
    let val = lit.value();
    if val.trim().is_empty() {
        return Err((
            lit.span(),
            "template input path argument must not be empty".to_string(),
        ));
    }
    Ok(val)
}
