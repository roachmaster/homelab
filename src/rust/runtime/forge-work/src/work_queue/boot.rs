//! Effect-free `PreparedGroup` registrar and `Factory` wiring for `WorkQueueService`.

use super::memory::MemoryWorkQueueStore;
use super::port::{WorkQueueRequest, WorkQueueResponse};
use super::service::{ClockMsFn, WorkQueueService};
use super::types::{validate_owner_id, validate_project_alias, WorkQueueError};
use crate::kernel::VisibilityBoundary;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

pub const WORK_QUEUE_STORE_BINDING: &str = "forge.work.queue_store";
pub const WORK_QUEUE_SERVICE_BINDING: &str = "forge.work.queue_service";
pub const WORK_QUEUE_SERVICE_GROUP_ID: &str = "forge.work.queue_service";
pub const WORK_QUEUE_MEMORY_STORE_GROUP_ID: &str = "forge.work.memory_queue_store";

/// Validated configuration for composing `WorkQueueService`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkQueueConfig {
    pub owner_id: String,
    pub allowed_projects: BTreeSet<String>,
}

impl WorkQueueConfig {
    pub fn new(owner_id: impl Into<String>, allowed_projects: BTreeSet<String>) -> Self {
        Self {
            owner_id: owner_id.into(),
            allowed_projects,
        }
    }

    pub fn validate(&self) -> Result<(), WorkQueueError> {
        validate_owner_id(&self.owner_id)?;
        if self.allowed_projects.is_empty() {
            return Err(WorkQueueError::Validation(
                "WorkQueueConfig.allowed_projects must not be empty".into(),
            ));
        }
        for project in &self.allowed_projects {
            validate_project_alias(project)?;
        }
        Ok(())
    }
}

/// Boot registration error for `work_queue`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkQueueBootError {
    Config(WorkQueueError),
    Registration(RegistrationError),
}

impl fmt::Display for WorkQueueBootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(e) => write!(f, "{e}"),
            Self::Registration(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for WorkQueueBootError {}

impl From<WorkQueueError> for WorkQueueBootError {
    fn from(value: WorkQueueError) -> Self {
        Self::Config(value)
    }
}

impl From<RegistrationError> for WorkQueueBootError {
    fn from(value: RegistrationError) -> Self {
        Self::Registration(value)
    }
}

/// Effect-free recipe producing `WorkQueueService<S>` once the store provider is created.
#[derive(Clone)]
pub struct WorkQueueServiceFactory {
    config: WorkQueueConfig,
    clock_ms: Option<ClockMsFn>,
}

impl WorkQueueServiceFactory {
    pub fn config(&self) -> &WorkQueueConfig {
        &self.config
    }

    pub fn build<S>(&self, store: S) -> Result<WorkQueueService<S>, WorkQueueError>
    where
        S: IoClient<
            Request = WorkQueueRequest,
            Response = WorkQueueResponse,
            Error = WorkQueueError,
        >,
    {
        match &self.clock_ms {
            Some(clock) => WorkQueueService::with_clock(
                self.config.owner_id.clone(),
                self.config.allowed_projects.clone(),
                store,
                Arc::clone(clock),
            ),
            None => WorkQueueService::new(
                self.config.owner_id.clone(),
                self.config.allowed_projects.clone(),
                store,
            ),
        }
    }
}

/// Stage `WorkQueueServiceFactory` into a `PreparedGroup` requiring `WORK_QUEUE_STORE_BINDING`.
pub fn register_service(
    config: WorkQueueConfig,
) -> Result<PreparedGroup<WorkQueueServiceFactory>, WorkQueueBootError> {
    register_service_with_clock(config, None)
}

/// Stage `WorkQueueServiceFactory` with an optional injected clock for deterministic tests.
pub fn register_service_with_clock(
    config: WorkQueueConfig,
    clock_ms: Option<ClockMsFn>,
) -> Result<PreparedGroup<WorkQueueServiceFactory>, WorkQueueBootError> {
    config.validate()?;
    PreparedGroup::new(
        WORK_QUEUE_SERVICE_GROUP_ID,
        &[WORK_QUEUE_SERVICE_BINDING],
        &[WORK_QUEUE_STORE_BINDING],
        WorkQueueServiceFactory { config, clock_ms },
    )
    .map_err(Into::into)
}

/// In-memory store factory implementing the exact same `WORK_QUEUE_STORE_BINDING` boundary.
pub mod memory {
    use super::*;

    #[derive(Clone)]
    pub struct MemoryWorkQueueStoreFactory {
        store: MemoryWorkQueueStore,
    }

    impl Factory<MemoryWorkQueueStore> for MemoryWorkQueueStoreFactory {
        type Error = std::convert::Infallible;

        fn create(&self) -> Result<MemoryWorkQueueStore, Self::Error> {
            Ok(self.store.clone())
        }
    }

    pub fn register_store(
        owner_id: impl Into<String>,
        visibility_boundary: VisibilityBoundary,
    ) -> Result<PreparedGroup<MemoryWorkQueueStoreFactory>, WorkQueueBootError> {
        let owner_id = owner_id.into();
        validate_owner_id(&owner_id)?;
        let store = MemoryWorkQueueStore::new(owner_id, visibility_boundary);
        register_existing_store(store)
    }

    pub fn register_existing_store(
        store: MemoryWorkQueueStore,
    ) -> Result<PreparedGroup<MemoryWorkQueueStoreFactory>, WorkQueueBootError> {
        validate_owner_id(store.owner_id())?;
        PreparedGroup::new(
            WORK_QUEUE_MEMORY_STORE_GROUP_ID,
            &[WORK_QUEUE_STORE_BINDING],
            &[],
            MemoryWorkQueueStoreFactory { store },
        )
        .map_err(Into::into)
    }
}
