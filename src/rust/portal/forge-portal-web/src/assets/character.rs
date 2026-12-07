//! Fixed, compile-time character showcase assets. Authoring scripts are never served.
forge_macros::render_template!(
    "portal/forge-portal-web/resources/character_assets.yaml",
    "portal/forge-portal-web/templates/embedded_assets.tmpl",
    "portal/forge-portal-web/resources/embedded_assets.schema.yaml",
);
