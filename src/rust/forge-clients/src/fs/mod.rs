//! Synchronous general-purpose filesystem `IoClient` and [`FsOps`] facade for `forge-clients`.

mod modules;

/// Binding identifier published when the `fs` client is enabled in `FacadeConfig`.
pub const FS_BINDING: &str = "forge.clients.fs";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::memory::MemoryFsClient;
pub use modules::ops::{DynFsIo, FsOps, FsService};
pub use modules::spy::{spy_fs, FsSpyEntry, FsSpyIoClient, FsSpyRecorder, RecordedFsError};
pub use modules::system::SystemFsClient;
pub use modules::types::{FsConfig, FsError, FsRequest, FsResponse};
