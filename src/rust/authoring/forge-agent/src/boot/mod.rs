//! Composition root for agent startup. Typed configuration is loaded and
//! validated here; host assembly selects implementations from the resulting plan.

pub(crate) mod config;
#[cfg(all(unix, feature = "driver"))]
#[path = "../driver/boot/mod.rs"]
pub mod driver;
pub(crate) mod host;

#[cfg(test)]
mod tests;
