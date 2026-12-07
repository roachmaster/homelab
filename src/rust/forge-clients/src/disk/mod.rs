//! Synchronous local disk `IoClient` and [`DiskOps`] facade.

mod client;
#[cfg(any(test, feature = "test-doubles"))]
mod memory;
mod ops;
mod spy;

pub use client::{
    register, ConfigError, DirectoryEntry, DirectoryListing, DiskClient, DiskClientFactory,
    DiskConfig, DiskError, DiskFactories, DiskOperation, DiskRequest, DiskResponse, EntryKind,
    PermissionInfo, PermissionInspection, CLIENT_BINDING, DISK_BINDING,
};
#[cfg(any(test, feature = "test-doubles"))]
pub use memory::MemoryDiskClient;
pub use ops::{DiskOps, DiskService, DynDiskIo};
pub use spy::{spy_disk, DiskSpyEntry, DiskSpyIoClient, DiskSpyRecorder, RecordedDiskError};
