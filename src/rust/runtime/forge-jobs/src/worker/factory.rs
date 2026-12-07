use super::config::WorkerConfig;
use super::runtime::Worker;
use crate::{JobError, JobStore};
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::Factory;
use std::sync::Arc;

pub struct WorkerRecipe(WorkerConfig);

impl WorkerRecipe {
    pub fn bind<S: JobStore>(self, store: Arc<S>) -> WorkerFactory<S> {
        WorkerFactory {
            store,
            config: self.0,
        }
    }
}

pub struct WorkerFactory<S> {
    store: Arc<S>,
    config: WorkerConfig,
}

impl<S: JobStore> Factory<Worker> for WorkerFactory<S> {
    type Error = JobError;

    fn create(&self) -> Result<Worker, Self::Error> {
        Worker::start(Arc::clone(&self.store), self.config)
    }
}

pub fn register_worker(config: WorkerConfig) -> Result<PreparedGroup<WorkerRecipe>, JobError> {
    config.validate()?;
    Ok(PreparedGroup::new(
        "durable.jobs.execution",
        &["durable.jobs.worker"],
        &["durable.jobs.store"],
        WorkerRecipe(config),
    )
    .expect("fixed job worker group"))
}
