//! Supervised job worker.

mod config;
mod factory;
mod runtime;

pub use config::WorkerConfig;
pub use factory::{register_worker, WorkerFactory, WorkerRecipe};
pub use runtime::Worker;
