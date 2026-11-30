//! Bounded `make` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `make` client is enabled in `FacadeConfig`.
pub const MAKE_BINDING: &str = "forge.clients.make";
/// Registry group identifier for standalone `make::register`.
pub const MAKE_GROUP_ID: &str = "forge.clients.make";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_make, MemoryMakeClient};
pub use modules::boot::{register, register_with, spy_make, MakeFactory, MakeSpyClient};
pub use modules::client::{MakeClient, MakePolicy, MakeRunOptions, MakeVar, DEFAULT_MAKE_PROGRAM};
pub use modules::ops::{BoxedMakeClient, MakeOps};
