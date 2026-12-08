//! Reusable browser boundary primitives: worker WASM ABI export plumbing
//! and an opt-in native declarative asset generator.
//!
//! Application UI is declared in typed components, validated YAML theme tokens,
//! and typed transport bindings. No portal-specific routes or domain logic
//! live in this crate.

pub mod wasm;

#[cfg(feature = "build-assets")]
pub mod generate;

pub use wasm::WasmWorkerCell;

#[cfg(feature = "build-assets")]
pub use generate::{
    emit_html, register_assets, register_mounted_assets, render_mounted_shell, AssetBundle,
    AssetConfig, AssetError, AssetFactory, ButtonEmphasis, Component, Document, HeaderBinding,
    ListDetailNavigation, MountOptions, PanePosition, RequestBinding, RequestPolicy, SiteRoute,
    TextStyle, Theme, TimerBinding, Transport, WorkspaceCheckpoint,
};
