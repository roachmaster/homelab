//! Bounded `apt-get` and `dpkg-query` client facade over [`crate::process`].

forge_macros::render_template!(
    "forge-clients/resources/apt.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
