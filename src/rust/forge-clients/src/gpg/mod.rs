//! Bounded `gpg` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `gpg` client is enabled in `FacadeConfig`.
pub const GPG_BINDING: &str = "forge.clients.gpg";
/// Registry group identifier for standalone `gpg::register`.
pub const GPG_GROUP_ID: &str = "forge.clients.gpg";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_gpg, MemoryGpgClient};
pub use modules::boot::{register, register_with, spy_gpg, GpgFactory, GpgSpyClient};
pub use modules::client::{GpgClient, GpgPolicy, GpgShowKeysOptions, DEFAULT_GPG_PROGRAM};
pub use modules::ops::{BoxedGpgClient, GpgOps};
