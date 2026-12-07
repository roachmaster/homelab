//! Compatibility WASM worker ABI shim for `forge_ide_web.wasm`.
//!
//! The canonical Portal IDE `/app.wasm` worker entrypoint now lives in
//! `forge-portal-web/src/wasm.rs`. This one-line re-export shim remains in
//! `forge-ide-web` alongside the untouched `playtest` module so existing
//! `forge_ide_web.wasm` harnesses (`wasm_abi.mjs`, `playtest-wire.mjs`, and
//! `forge-repo ui build`) keep working until the playtest extraction switches
//! them to `forge-portal-web` and `forge-playtest-web`.

forge_ui_web::export_wasm_worker!(forge_ide_ui::UiModel);
