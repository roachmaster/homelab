//! Compatibility facade and playtest WASM boundary.
//!
//! Reusable declarative UI emitters and worker ABI export plumbing live in
//! `forge-ui-web`. Portal IDE declarations, routes, hooks, and the standalone
//! `/app.wasm` worker entrypoint live in `forge-portal-web`.
//!
//! This crate retains the untouched `playtest` WASM module (pending game/playtest
//! extraction), the legacy `forge-ui-assets` CLI entrypoint, and Portal-facing
//! re-export shims so existing callers and checks keep working unchanged.

#[cfg(target_arch = "wasm32")]
mod playtest;
#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(feature = "build-assets")]
pub use forge_portal_web::component;

pub use forge_ui_web::{export_wasm_worker, WasmWorkerCell};

#[cfg(feature = "build-assets")]
pub mod generate;
