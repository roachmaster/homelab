//! Bounded `ss` (socket statistics) client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `ss` client is enabled in `FacadeConfig`.
pub const SS_BINDING: &str = "forge.clients.ss";
/// Registry group identifier for standalone `ss::register`.
pub const SS_GROUP_ID: &str = "forge.clients.ss";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_ss, MemorySsClient};
pub use modules::boot::{register, register_with, spy_ss, SsFactory, SsSpyClient};
pub use modules::client::{SsClient, SsListOptions, SsPolicy, DEFAULT_SS_PROGRAM};
pub use modules::ops::{BoxedSsClient, SsOps};
