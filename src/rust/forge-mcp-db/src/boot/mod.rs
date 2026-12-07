//! Standard `boot` module for `forge-mcp-db`.
//!
//! Promotes `task_read.rs`'s `IoClient` + `Factory` pattern across `backend`
//! (`SqlQueryRequest`), `auth` (`TokenStoreRequest`), and `oauth`
//! (`OAuthStoreRequest`), keeping the HTTP listener in the thin binary.

mod gateway;
#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;
mod query_backend;
mod registration;

#[cfg(test)]
mod tests;

pub use gateway::assemble_gateway;
pub use query_backend::{assemble_backend, assemble_backend_with};

pub use registration::{
    register, register_with, AuthFactory, BackendFactory, BootError, Config, Factories,
    FileTokenStore, GenericFactories, InjectedFactory, OAuthFactory, OAuthStoreRequest,
    OAuthStoreResponse, SqlBackendClient, SqlQueryRequest, SqliteOAuthClient, TaskReadFactory,
    TaskReadRecipe, TokenStoreRequest, TokenStoreResponse, AUTH_BINDING, BACKEND_BINDING, GROUP_ID,
    OAUTH_BINDING, PG_SESSION_BINDING, TASK_READ_BINDING,
};
