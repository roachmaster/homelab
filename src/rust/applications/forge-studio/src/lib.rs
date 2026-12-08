//! Forge Studio: private game-project build control, signed preview
//! listener and build worker (Rust port of
//! src/resources/deploy/mission-control/studio). The store speaks to the forge_game
//! schema with Studio's own database roles.

#![forbid(unsafe_code)]

pub mod artifact;
pub mod boot;
#[cfg(feature = "relay")]
pub mod relay;
pub mod service;
pub mod store;
pub mod ui;
