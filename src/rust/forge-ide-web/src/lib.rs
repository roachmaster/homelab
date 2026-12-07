//! Portal browser boundary: real WASM facade plus an opt-in native asset generator.
//! Reusable declarative UI emitters and worker ABI export plumbing live in
//! `forge-ui-web`; this crate owns Portal IDE declarations, routes, and hooks
//! and re-exports the moved primitives so existing callers keep working.

#[cfg(target_arch = "wasm32")]
mod playtest;
#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(feature = "build-assets")]
#[doc(hidden)]
pub use forge_ui_web as __forge_ui_web;

pub use forge_ui_web::{export_wasm_worker, WasmWorkerCell};

#[cfg(feature = "build-assets")]
pub mod generate;
