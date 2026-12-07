//! PostgreSQL admission, event history and attempt fencing for
//! Forge Studio (studio_store.py). A synchronous facade over
//! tokio-postgres: one connection per transaction, like the Python
//! store. The DSN names Studio's own forge_game roles — this store
//! deliberately does not use the forge_agent adapter.

mod admission;
mod client;
mod error;
mod facade;
mod history;
mod lease;
mod rows;
mod session;
mod strategies;

pub use client::{PgStudioStoreClient, StudioStoreRequest, StudioStoreResponse};
pub use error::{StoreError, StoreResult};
pub use facade::Store;
pub use lease::{LEASE_SECONDS, MAX_ATTEMPTS};
pub use rows::{BuildRow, EventRow};
