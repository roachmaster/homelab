//! Typed resource declarations rendered from reviewed CRUD policy YAML.

use super::policy::ResourceDeclaration;

forge_macros::render_template!(
    "runtime/forge-postgres/resources/crud_policies.yaml",
    "runtime/forge-postgres/templates/crud_policies.tmpl",
    "runtime/forge-postgres/resources/crud_policies.schema.yaml",
);
