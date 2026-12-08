//! PostgreSQL admission, event history and attempt fencing for
//! Forge Studio (`forge_game.builds` and `forge_game.build_events`).
//!
//! Under the `server` feature, persistence routes through `forge-postgres`'s
//! `DatabaseSessionFactory` / `TransactionClient` / `Tx` / `DatabaseRow`
//! surface using Studio's own `forge_game` roles (`forge_studio_api` and
//! `forge_studio_worker`), keeping one short-lived transaction per operation.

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
#[cfg(all(test, feature = "server"))]
mod tests;

#[cfg(feature = "server")]
pub use client::PgStudioStoreClient;
pub use client::{StudioStoreRequest, StudioStoreResponse};
pub use error::{StoreError, StoreResult};
#[cfg(feature = "server")]
pub use facade::Store;
#[cfg(feature = "server")]
pub use lease::{LEASE_SECONDS, MAX_ATTEMPTS};
pub use rows::{BuildRow, EventRow};
