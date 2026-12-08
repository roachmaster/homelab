//! Bounded safe worker cell wrapper for [`crate::ui::StudioModel`].
//!
//! Uses safe Rust for all model and buffer operations and exposes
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
