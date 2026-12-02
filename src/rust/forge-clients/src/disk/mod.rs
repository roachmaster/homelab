//! Synchronous local disk `IoClient` and [`DiskOps`] facade.

mod modules;

/// Binding identifier published when the `disk` client is enabled in `FacadeConfig`.
pub const DISK_BINDING: &str = "forge.clients.disk";

pub use modules::client::{
    register, ConfigError, DirectoryEntry, DirectoryListing, DiskClient, DiskClientFactory,
    DiskConfig, DiskError, DiskFactories, DiskOperation, DiskRequest, DiskResponse, EntryKind,
    PermissionInfo, PermissionInspection, CLIENT_BINDING,
};
#[cfg(any(test, feature = "test-doubles"))]
pub use modules::memory::MemoryDiskClient;
pub use modules::ops::{DiskOps, DiskService, DynDiskIo};
pub use modules::spy::{
    spy_disk, DiskSpyEntry, DiskSpyIoClient, DiskSpyRecorder, RecordedDiskError,
};
