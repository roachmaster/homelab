//! Typed source conversation. Names come from an accepted report, not a URL.

mod contract;
mod source;
mod validate;

pub use contract::{SourceCall, SourceReply, SourceSelection, IDE_SOURCE};
pub use source::{RemoteSourceInput, RemoteSourceTask};
pub use validate::{native_path, validate_reply, validate_selection};
