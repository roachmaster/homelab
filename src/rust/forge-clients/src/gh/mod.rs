//! Bounded GitHub CLI (`gh`) client facade over [`crate::process`].

forge_macros::render_template!(
    "forge-clients/resources/gh.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
