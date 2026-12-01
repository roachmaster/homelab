//! Bounded `ss` (socket statistics) client facade over [`crate::process`].

forge_macros::render_template!(
    "forge-clients/resources/ss.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
