//! Synchronous general-purpose filesystem `IoClient` and [`FsOps`] facade for `forge-clients`.

#[cfg(any(test, feature = "test-doubles"))]
mod memory;
mod ops;
mod private_transfer;
mod publish_directory;
mod spy;
mod system;
#[cfg(test)]
mod tests;
mod types;

#[cfg(any(test, feature = "test-doubles"))]
pub use memory::MemoryFsClient;
pub use ops::{DynFsIo, FsOps, FsService};
pub use spy::{spy_fs, FsSpyEntry, FsSpyIoClient, FsSpyRecorder, RecordedFsError};
pub use system::SystemFsClient;
pub use types::{FsConfig, FsError, FsRequest, FsResponse, FS_BINDING};
