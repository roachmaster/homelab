//! Bounded `ss` (socket statistics) client facade over [`crate::process`].

forge_macros::render_template!(
    "kernel/forge-clients/resources/ss.yaml",
    "kernel/forge-clients/templates/tool_family.tmpl",
    "kernel/forge-clients/resources/tool_family.schema.yaml"
);
