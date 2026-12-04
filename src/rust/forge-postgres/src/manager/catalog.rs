//! Typed resource declarations rendered from reviewed CRUD policy YAML.

use super::policy::ResourceDeclaration;

forge_macros::render_template!(
    "forge-postgres/resources/crud_policies.yaml",
    "forge-postgres/templates/crud_policies.tmpl",
    "forge-postgres/resources/crud_policies.schema.yaml",
);
