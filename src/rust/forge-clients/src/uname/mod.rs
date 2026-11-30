//! Bounded `uname` host identification client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `uname` client is enabled in `FacadeConfig`.
pub const UNAME_BINDING: &str = "forge.clients.uname";
/// Registry group identifier for standalone `uname::register`.
pub const UNAME_GROUP_ID: &str = "forge.clients.uname";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_uname, MemoryUnameClient};
pub use modules::boot::{register, register_with, spy_uname, UnameFactory, UnameSpyClient};
pub use modules::client::{UnameClient, UnamePolicy, UnameQueryOptions, DEFAULT_UNAME_PROGRAM};
pub use modules::ops::{BoxedUnameClient, UnameOps};
