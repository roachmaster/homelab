//! Standard `boot` module for `forge-jobs`.
//!
//! Exposes fixed `GROUP_ID` and `STORE_BINDING` / `WORKER_BINDING` constants,
//! pure `Config`, typed `BootError`, `JobStoreRequest` / `JobStoreResponse`
//! `IoClient` contract, effect-free `register` / `register_worker_group` /
//! `register_with`, and `boot::memory::MemoryJobStore`.

mod config;
mod registration;

pub use config::{BootError, Config};

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register, register_legacy_store, register_legacy_worker, register_with, register_worker_group,
    Factories, GenericFactories, InjectedStoreFactory, JobStoreClient, JobStoreRequest,
    JobStoreResponse, StoreFactory, WorkerFactory, WorkerRecipe, GROUP_ID, STORE_BINDING,
    WORKER_BINDING, WORKER_GROUP_ID,
};
