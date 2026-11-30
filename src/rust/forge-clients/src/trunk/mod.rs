//! Bounded `trunk` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `trunk` client is enabled in `FacadeConfig`.
pub const TRUNK_BINDING: &str = "forge.clients.trunk";
/// Registry group identifier for standalone `trunk::register`.
pub const TRUNK_GROUP_ID: &str = "forge.clients.trunk";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_trunk, MemoryTrunkClient};
pub use modules::boot::{register, register_with, spy_trunk, TrunkFactory, TrunkSpyClient};
pub use modules::client::{TrunkBuildOptions, TrunkClient, TrunkPolicy, DEFAULT_TRUNK_PROGRAM};
pub use modules::ops::{BoxedTrunkClient, TrunkOps};
