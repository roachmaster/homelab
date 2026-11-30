//! Bounded `rclone` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `rclone` client is enabled in `FacadeConfig`.
pub const RCLONE_BINDING: &str = "forge.clients.rclone";
/// Registry group identifier for standalone `rclone::register`.
pub const RCLONE_GROUP_ID: &str = "forge.clients.rclone";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_rclone, MemoryRcloneClient};
pub use modules::boot::{register, register_with, spy_rclone, RcloneFactory, RcloneSpyClient};
pub use modules::client::{
    RcloneClient, RcloneCommonOptions, RcloneLocation, RclonePolicy, RcloneTargetOptions,
    RcloneTransferOptions, DEFAULT_RCLONE_PROGRAM,
};
pub use modules::ops::{BoxedRcloneClient, RcloneOps};
