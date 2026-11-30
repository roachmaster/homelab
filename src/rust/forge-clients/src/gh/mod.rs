//! Bounded GitHub CLI (`gh`) client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `gh` client is enabled in `FacadeConfig`.
pub const GH_BINDING: &str = "forge.clients.gh";
/// Registry group identifier for standalone `gh::register`.
pub const GH_GROUP_ID: &str = "forge.clients.gh";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_gh, MemoryGhClient};
pub use modules::boot::{register, register_with, spy_gh, GhFactory, GhSpyClient};
pub use modules::client::{GhApiOptions, GhClient, GhHttpMethod, GhPolicy, DEFAULT_GH_PROGRAM};
pub use modules::ops::{BoxedGhClient, GhOps};
