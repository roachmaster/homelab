//! Fixed, compile-time character showcase assets. Authoring scripts are never served.
forge_macros::render_template!(
    "forge-ide-web-host/resources/character_assets.yaml",
    "forge-ide-web-host/templates/embedded_assets.tmpl",
    "forge-ide-web-host/resources/embedded_assets.schema.yaml",
);
