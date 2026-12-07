//! PostgreSQL admission, event history and attempt fencing for
//! Forge Studio (studio_store.py). A synchronous facade over
//! tokio-postgres: one connection per transaction, like the Python
//! store. The DSN names Studio's own forge_game roles — this store
//! deliberately does not use the forge_agent adapter.

#[cfg(feature = "server")]
mod admission;
mod client;
mod error;
#[cfg(feature = "server")]
mod facade;
#[cfg(feature = "server")]
mod history;
#[cfg(feature = "server")]
mod lease;
mod rows;
#[cfg(feature = "server")]
mod session;
#[cfg(feature = "server")]
mod strategies;

#[cfg(feature = "server")]
pub use client::PgStudioStoreClient;
pub use client::{StudioStoreRequest, StudioStoreResponse};
pub use error::{StoreError, StoreResult};
#[cfg(feature = "server")]
pub use facade::Store;
#[cfg(feature = "server")]
pub use lease::{LEASE_SECONDS, MAX_ATTEMPTS};
pub use rows::{BuildRow, EventRow};
