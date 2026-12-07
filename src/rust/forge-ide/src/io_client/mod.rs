//! Native filesystem access contracts and explicitly granted root strategies.

mod error;
mod request;
pub mod strategies;

pub use error::FsError;
pub(crate) use request::WRITE_JOURNAL;
pub use request::{EntryKind, FsEntry, FsRequest, FsResponse};
#[cfg(all(unix, feature = "managed-writes"))]
pub use strategies::managed_write;
pub use strategies::NativeFiles;
