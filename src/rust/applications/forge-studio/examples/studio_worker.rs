//! Build target for the mounted Studio browser worker. Only the export macro
//! declares unmangled symbols. The application library forbids unsafe code.
#[cfg(target_arch = "wasm32")]
forge_ui_web::export_wasm_worker!(forge_studio::ui::StudioModel);
