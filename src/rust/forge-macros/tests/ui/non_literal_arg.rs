const DATA: &str = "fixtures/data.yaml";

forge_macros::render_template!(
    DATA,
    "fixtures/template.tmpl",
    "fixtures/schema.yaml"
);

fn main() {}
