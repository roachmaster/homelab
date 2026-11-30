//! Bounded `rustc` compiler and version-query client facade over [`crate::process`].

forge_macros::render_template!(
    "forge-clients/resources/rustc.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
