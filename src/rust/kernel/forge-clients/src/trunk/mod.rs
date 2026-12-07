//! Bounded `trunk` client facade over [`crate::process`].

forge_macros::render_template!(
    "kernel/forge-clients/resources/trunk.yaml",
    "kernel/forge-clients/templates/tool_family.tmpl",
    "kernel/forge-clients/resources/tool_family.schema.yaml"
);
