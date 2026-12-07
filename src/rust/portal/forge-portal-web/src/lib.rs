//! Portal IDE web application crate: `/app.wasm` worker entrypoint plus an
//! opt-in native asset generator built on top of `forge-ui-web`.
//!
//! Reusable declarative UI emitters and worker ABI export plumbing live in
//! `forge-ui-web`; this crate owns Portal routes, `PortalDocument`, Portal
//! editor and leave-confirmation hooks, workspace checkpoint bindings, and the
//! Portal `UiModel` WASM worker entry.

#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(feature = "build-assets")]
#[doc(hidden)]
pub use forge_ui_web as __forge_ui_web;

pub use forge_ui_web::{export_wasm_worker, WasmWorkerCell};

#[cfg(feature = "build-assets")]
pub mod generate;
