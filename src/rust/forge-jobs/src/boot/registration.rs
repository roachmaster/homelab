//! Durable job store and worker service registration.

#[cfg(any(test, feature = "test-doubles"))]
#[path = "memory.rs"]
pub mod memory;

use super::config::validate_worker_config;
pub use super::config::{BootError, Config};
use crate::{
    Claim, FileStore, JobError, JobId, JobStore, Owner, Receipt, Status, StoreConfig,
    StoreFactory as InnerStoreFactory, Work, Worker, WorkerConfig,
    WorkerRecipe as InnerWorkerRecipe,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::sync::Arc;

pub const GROUP_ID: &str = "forge.jobs";
pub const WORKER_GROUP_ID: &str = "forge.jobs.worker";
pub const STORE_BINDING: &str = "forge.jobs.store";
pub const WORKER_BINDING: &str = "forge.jobs.worker";

/// Prepared request over a `JobStore` `IoClient` boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobStoreRequest {
    Submit {
        owner: Owner,
        key: String,
        work: Work,
    },
    Status {
        owner: Owner,
        id: JobId,
    },
    Cancel {
        owner: Owner,
        id: JobId,
    },
    Claim {
        now: u64,
        lease: u64,
        retries: u32,
    },
    Renew {
        claim: Claim,
        now: u64,
        lease: u64,
    },
    Finish {
        claim: Claim,
        now: u64,
        result: u64,
    },
}

/// Typed outcome from a `JobStoreRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobStoreResponse {
    Submitted(Receipt),
    Status(Status),
    Cancelled(Status),
    Claimed(Option<Claim>),
    Unit,
}

/// Generic `IoClient` adapter over any `JobStore` implementation.
#[derive(Clone, Debug)]
pub struct JobStoreClient<S> {
    store: Arc<S>,
}

impl<S> JobStoreClient<S> {
    pub fn new(store: Arc<S>) -> Self {
        Self { store }
    }

    pub fn store(&self) -> &Arc<S> {
        &self.store
    }
}

impl<S: JobStore> IoClient for JobStoreClient<S> {
    type Request = JobStoreRequest;
    type Response = JobStoreResponse;
    type Error = JobError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            JobStoreRequest::Submit { owner, key, work } => self
                .store
                .submit(&owner, &key, work)
                .map(JobStoreResponse::Submitted),
            JobStoreRequest::Status { owner, id } => {
                self.store.status(&owner, id).map(JobStoreResponse::Status)
            }
            JobStoreRequest::Cancel { owner, id } => self
                .store
                .cancel(&owner, id)
                .map(JobStoreResponse::Cancelled),
            JobStoreRequest::Claim {
                now,
                lease,
                retries,
            } => self
                .store
                .claim(now, lease, retries)
                .map(JobStoreResponse::Claimed),
            JobStoreRequest::Renew { claim, now, lease } => self
                .store
                .renew(claim, now, lease)
                .map(|()| JobStoreResponse::Unit),
            JobStoreRequest::Finish { claim, now, result } => self
                .store
                .finish(claim, now, result)
                .map(|()| JobStoreResponse::Unit),
        }
    }
}

/// Repeatable `Factory` for `Arc<FileStore>` returning `BootError`.
#[derive(Clone, Debug)]
pub struct StoreFactory {
    config: StoreConfig,
}

impl Factory<Arc<FileStore>> for StoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<Arc<FileStore>, Self::Error> {
        let store = FileStore::open(self.config.clone())
            .map_err(|err| BootError::Construction(err.to_string()))?;
        Ok(Arc::new(store))
    }
}

/// 2-stage recipe for the job worker; binds any `Arc<S: JobStore>` after freeze.
#[derive(Clone, Copy, Debug)]
pub struct WorkerRecipe {
    config: WorkerConfig,
}

impl WorkerRecipe {
    pub fn bind<S: JobStore>(self, store: Arc<S>) -> WorkerFactory<S> {
        WorkerFactory {
            store,
            config: self.config,
        }
    }
}

/// Repeatable `Factory` starting a supervised `Worker` over a bound `JobStore`.
pub struct WorkerFactory<S> {
    store: Arc<S>,
    config: WorkerConfig,
}

impl<S: JobStore> Factory<Worker> for WorkerFactory<S> {
    type Error = BootError;

    fn create(&self) -> Result<Worker, Self::Error> {
        Worker::start(Arc::clone(&self.store), self.config)
            .map_err(|err| BootError::Construction(err.to_string()))
    }
}

/// Generic repeatable `Factory` for a caller-injected `JobStoreClient<S>`.
#[derive(Clone, Debug)]
pub struct InjectedStoreFactory<S> {
    store: Arc<S>,
}

impl<S: JobStore> Factory<JobStoreClient<S>> for InjectedStoreFactory<S> {
    type Error = BootError;

    fn create(&self) -> Result<JobStoreClient<S>, Self::Error> {
        Ok(JobStoreClient::new(Arc::clone(&self.store)))
    }
}

/// Cohesive factory bundle returned by `boot::register` for the durable store group.
#[derive(Clone, Debug)]
pub struct Factories {
    pub store: StoreFactory,
    pub worker: WorkerRecipe,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>`.
pub struct GenericFactories<S> {
    pub store: InjectedStoreFactory<S>,
    pub worker: WorkerFactory<S>,
}

/// Effect-free production registrar for the `forge-jobs` store group (`provides: [STORE_BINDING]`).
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[STORE_BINDING],
        &[],
        Factories {
            store: StoreFactory {
                config: config.store,
            },
            worker: WorkerRecipe {
                config: config.worker,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Effect-free registrar for the supervised worker group (`provides: [WORKER_BINDING]`,
/// `requires: [STORE_BINDING]`).
pub fn register_worker_group(
    config: WorkerConfig,
) -> Result<PreparedGroup<WorkerRecipe>, BootError> {
    validate_worker_config(config)?;
    PreparedGroup::new(
        WORKER_GROUP_ID,
        &[WORKER_BINDING],
        &[STORE_BINDING],
        WorkerRecipe { config },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting an injected `JobStore` double directly.
pub fn register_with<S: JobStore>(
    config: Config,
    store: Arc<S>,
) -> Result<PreparedGroup<GenericFactories<S>>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[STORE_BINDING, WORKER_BINDING],
        &[],
        GenericFactories {
            store: InjectedStoreFactory {
                store: Arc::clone(&store),
            },
            worker: WorkerFactory {
                store,
                config: config.worker,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Backward-compatible wrapper delegating to `crate::register_store`.
pub fn register_legacy_store(
    config: StoreConfig,
) -> Result<PreparedGroup<InnerStoreFactory>, JobError> {
    crate::register_store(config)
}

/// Backward-compatible wrapper delegating to `crate::register_worker`.
pub fn register_legacy_worker(
    config: WorkerConfig,
) -> Result<PreparedGroup<InnerWorkerRecipe>, JobError> {
    crate::register_worker(config)
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
