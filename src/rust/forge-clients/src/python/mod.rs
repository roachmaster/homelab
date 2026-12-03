//! Bounded `python3` client facade over [`crate::process`].

forge_macros::render_template!(
    "forge-clients/resources/python.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
