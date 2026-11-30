mod expand;
mod yaml;

#[proc_macro]
pub fn render_template(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    expand::render_template(input.into()).into()
}
