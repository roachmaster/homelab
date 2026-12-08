//! Fixed, compile-time character showcase assets. Authoring scripts are never served.
forge_macros::render_template!(
    "applications/forge-portal-web/resources/character_assets.yaml",
    "applications/forge-portal-web/templates/embedded_assets.tmpl",
    "applications/forge-portal-web/resources/embedded_assets.schema.yaml",
);
