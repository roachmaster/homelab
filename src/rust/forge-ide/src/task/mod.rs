//! Typed local inspection and bounded source-read tasks. Filesystem calls remain injected.

#[cfg(feature = "cli")]
pub mod cli;
mod command;
mod inspect;
pub mod source;

pub use command::{InspectError, InspectRequest, Limits};
pub use inspect::InspectTask;
