//! Synchronous header-selected dispatch with mandatory admission and variant checks.
//!
//! No transports, domain enum, provider lookup, async runtime or global registry.
//! Admission, payload classification/equality and handlers are trusted caller code.
//! Their panics propagate; the bridge does not catch panics or roll back effects.

mod dispatch;
mod error;
mod registry;
#[cfg(test)]
mod tests;

pub use dispatch::Bridge;
pub use error::{DispatchError, DuplicateRoute};
pub use registry::{Registry, RegistryBuilder};
