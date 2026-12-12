//! File-backed job store.

mod config;
mod file_store;
mod job_store;
mod records;

#[cfg(unix)]
pub use config::register_private_store;
pub use config::{register_store, StoreConfig, StoreFactory};
pub use file_store::FileStore;
