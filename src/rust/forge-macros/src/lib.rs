//! Compile-time procedural macros for rendering validated Forge templates.
//!
//! Rust requires `#[proc_macro]` entry points to reside at the crate root;
//! `render_template` stays a thin forwarding wrapper here and delegates all
//! argument parsing, workspace reads, YAML decoding, and expansion to
//! internal modules.

mod expand;
mod yaml;

#[proc_macro]
pub fn render_template(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    expand::render_template(input.into()).into()
}
