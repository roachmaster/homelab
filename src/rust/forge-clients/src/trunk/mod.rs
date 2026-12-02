//! Bounded `trunk` client facade over [`crate::process`].

forge_macros::render_template!(
    "forge-clients/resources/trunk.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
