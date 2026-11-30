//! Bounded `node` / `npx` runtime client facade over [`crate::process`].
//!
//! Distinct from [`crate::node`], which is the local node-observation `IoClient`.

forge_macros::render_template!(
    "forge-clients/resources/nodejs.yaml",
    "forge-clients/templates/tool_family.tmpl",
    "forge-clients/resources/tool_family.schema.yaml"
);
