//! Bounded `node` / `npx` runtime client facade over [`crate::process`].
//!
//! Distinct from [`crate::node`], which is the local node-observation `IoClient`.

mod modules;

/// Binding identifier published when the `nodejs` client is enabled in `FacadeConfig`.
pub const NODEJS_BINDING: &str = "forge.clients.nodejs";
/// Registry group identifier for standalone `nodejs::register`.
pub const NODEJS_GROUP_ID: &str = "forge.clients.nodejs";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_nodejs, MemoryNodeJsClient};
pub use modules::boot::{register, register_with, spy_nodejs, NodeJsFactory, NodeJsSpyClient};
pub use modules::client::{
    NodeJsClient, NodeJsPolicy, NodeScriptOptions, NpxOptions, DEFAULT_NODEJS_PROGRAM,
    DEFAULT_NPX_PROGRAM,
};
pub use modules::ops::{BoxedNodeJsClient, NodeJsOps};
