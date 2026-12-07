//! Bounded PostgreSQL CLI (`psql`, `initdb`, `pg_ctl`) client facade over [`crate::process`].

mod helpers;
pub use helpers::PsqlInput;

forge_macros::render_template!(
    "kernel/forge-clients/resources/pg.yaml",
    "kernel/forge-clients/templates/tool_family.tmpl",
    "kernel/forge-clients/resources/tool_family.schema.yaml"
);
