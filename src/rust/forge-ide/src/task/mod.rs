//! Typed local and optional remote inspection tasks. Filesystem and transport calls remain injected.

#[cfg(feature = "cli")]
pub mod cli;
mod command;
mod inspect;
#[cfg(feature = "remote")]
pub mod remote;
#[cfg(feature = "remote")]
pub mod remote_source;
pub mod source;

pub use command::{InspectError, InspectRequest, Limits};
pub use inspect::InspectTask;
