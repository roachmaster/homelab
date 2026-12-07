//! Fixed, compile-time character showcase assets. Authoring scripts are never served.
forge_macros::render_template!(
    "portal/forge-ide-web-host/resources/character_assets.yaml",
    "portal/forge-ide-web-host/templates/embedded_assets.tmpl",
    "portal/forge-ide-web-host/resources/embedded_assets.schema.yaml",
);
