//! Bounded, authenticated agent presence backed by a private local SQLite file.

#[cfg(any(test, feature = "test-doubles"))]
pub mod budget_fixture;
mod config;
mod provider;

#[cfg(test)]
mod tests;

pub use config::{
    validate_config, PresenceConfig, PresenceError, PresenceIdentity, DEFAULT_READER_TOKEN_FILE,
    DEFAULT_STORE_PATH, FRESH_SECONDS, HEARTBEAT_SECONDS, MAX_AGENTS,
};
pub use provider::{
    create_provider, create_with_clock, PresenceProvider, ReaderTokenAuth, SqlitePresenceStore,
};
