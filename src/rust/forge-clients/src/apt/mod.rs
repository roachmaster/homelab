//! Bounded `apt-get` and `dpkg-query` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `apt` client is enabled in `FacadeConfig`.
pub const APT_BINDING: &str = "forge.clients.apt";
/// Registry group identifier for standalone `apt::register`.
pub const APT_GROUP_ID: &str = "forge.clients.apt";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_apt, MemoryAptClient};
pub use modules::boot::{register, register_with, spy_apt, AptFactory, AptSpyClient};
pub use modules::client::{
    AptClient, AptInstallOptions, AptPolicy, AptUpdateOptions, DpkgQueryOptions,
    DEFAULT_APT_GET_PROGRAM, DEFAULT_DPKG_QUERY_PROGRAM,
};
pub use modules::ops::{AptOps, BoxedAptClient};
