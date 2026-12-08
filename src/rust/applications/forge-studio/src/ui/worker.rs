//! Bounded safe worker cell wrapper for [`crate::ui::StudioModel`].
//!
//! Keeps `forge-studio` strictly under `unsafe_code = "forbid"` while exposing
//! the exact `forge_ui_web::WasmWorkerCell` framing path consumed by the
//! `studio.wasm` worker ABI (`ABI_VERSION = 19`).

use super::model::StudioModel;
use forge_ui_web::WasmWorkerCell;

/// Reentry-safe worker ABI state cell driving [`StudioModel`].
pub type StudioWorkerCell = WasmWorkerCell<StudioModel>;

/// Construct a fresh [`StudioWorkerCell`] for native or WASM worker execution.
pub fn worker_cell() -> StudioWorkerCell {
    WasmWorkerCell::new()
}
