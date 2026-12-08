//! Portable snapshot and replay protocols for browser-hosted simulations.
//! A title binds its own level decoder, wire input and asset catalog at its WASM boundary.
pub const WASM_ROUTE: &str = "/playtest/game.wasm";

#[cfg(feature = "build-assets")]
pub mod browser;
pub mod replay;
#[cfg(any(test, target_arch = "wasm32"))]
mod runtime;
pub mod wire;
#[cfg(any(test, target_arch = "wasm32"))]
pub use runtime::{AssetBinding, AssetRole, AssetSlotId, Host, PlaytestGame};
