//! Bounded `rustc` compiler and version-query client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `rustc` client is enabled in `FacadeConfig`.
pub const RUSTC_BINDING: &str = "forge.clients.rustc";
/// Registry group identifier for standalone `rustc::register`.
pub const RUSTC_GROUP_ID: &str = "forge.clients.rustc";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_rustc, MemoryRustcClient};
pub use modules::boot::{register, register_with, spy_rustc, RustcFactory, RustcSpyClient};
pub use modules::client::{
    RustCrateType, RustEdition, RustEmitKind, RustOptLevel, RustcClient, RustcCompileOptions,
    RustcPolicy, DEFAULT_RUSTC_PROGRAM,
};
pub use modules::ops::{BoxedRustcClient, RustcOps};
