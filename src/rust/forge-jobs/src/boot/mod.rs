//! Standard `boot` module for `forge-jobs`.
//!
//! Exposes fixed `GROUP_ID` and `STORE_BINDING` / `WORKER_BINDING` constants,
//! pure `Config`, typed `BootError`, `JobStoreRequest` / `JobStoreResponse`
//! `IoClient` contract, effect-free `register` / `register_worker_group` /
//! `register_with`, and `boot::memory::MemoryJobStore`.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::{
    Claim, FileStore, JobError, JobId, JobStore, Owner, Receipt, Status, StoreConfig,
    StoreFactory as InnerStoreFactory, Work, Worker, WorkerConfig,
    WorkerRecipe as InnerWorkerRecipe,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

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

/// Pure startup configuration for `forge-jobs`.
#[derive(Clone, Debug)]
pub struct Config {
    pub store: StoreConfig,
    pub worker: WorkerConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            store: StoreConfig {
                directory: PathBuf::from("/var/lib/forge/jobs"),
                max_jobs: 256,
            },
            worker: WorkerConfig {
                poll_interval: Duration::from_millis(25),
                lease: Duration::from_secs(5),
                retries: 2,
            },
        }
    }
}

impl Config {
    pub fn new(directory: impl Into<PathBuf>, max_jobs: usize) -> Self {
        Self {
            store: StoreConfig {
                directory: directory.into(),
                max_jobs,
            },
            ..Self::default()
        }
    }

    /// Pure validation: checks store and worker bounds without touching disk or spawning threads.
    pub fn validate(&self) -> Result<(), BootError> {
        if self.store.directory.as_os_str().is_empty() || !(1..=4096).contains(&self.store.max_jobs)
        {
            return Err(BootError::Configuration(
                "invalid job store directory or max_jobs".into(),
            ));
        }
        validate_worker_config(self.worker)
    }
}

fn validate_worker_config(config: WorkerConfig) -> Result<(), BootError> {
    if config.poll_interval.is_zero()
        || config.poll_interval > Duration::from_secs(5)
        || !(1000..=300_000).contains(&config.lease.as_millis())
        || config.retries > 10
    {
        return Err(BootError::Configuration(
            "invalid job worker timing or retry configuration".into(),
        ));
    }
    Ok(())
}

/// Typed startup failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "jobs configuration error: {msg}"),
            Self::Registration(err) => write!(f, "jobs registration error: {err}"),
            Self::Construction(msg) => write!(f, "jobs construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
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
mod tests {
    use super::*;
    use crate::boot::memory::{MemoryJobStore, MemorySeed};
    use crate::State;
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config::new("", 10);
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = Config::new("/nonexistent/forge-jobs-boot-test", 16);
        let group = register(cfg).expect("register succeeds without touching disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), factories) = frozen.into_factories();
        assert!(matches!(
            factories.store.create(),
            Err(BootError::Construction(_))
        ));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap();
        let dup = reg
            .register(register(Config::default()).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(PreparedGroup::new("forge.jobs.conflict", &[STORE_BINDING], &[], ()).unwrap())
            .expect_err("conflicting store binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: STORE_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        assert_eq!(frozen.group_count(), 1);
    }

    // Conformance Test 3: missing or misordered requires fails at Registry::freeze()
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let worker_cfg = Config::default().worker;
        let missing = Registry::new()
            .register(register_worker_group(worker_cfg).unwrap())
            .unwrap()
            .freeze()
            .expect_err("worker without store fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, binding }
                if group == WORKER_GROUP_ID && binding == STORE_BINDING
        ));

        let misordered = Registry::new()
            .register(register_worker_group(worker_cfg).unwrap())
            .unwrap()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered store group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { group, .. } if group == WORKER_GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over MemoryJobStore
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let seed = MemorySeed::new(32);
        let worker_cfg = Config::default().worker;
        let frozen = Registry::new()
            .register(memory::register(seed).unwrap())
            .unwrap()
            .register(register_worker_group(worker_cfg).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let (((), mem_store_f), worker_recipe) = frozen.into_factories();
        let store_provider = Singleton::new(mem_store_f.create().unwrap());
        let store = Arc::clone(store_provider.acquire().unwrap());
        let client = JobStoreClient::new(Arc::clone(&store));

        let owner = Owner::new("leonardo").unwrap();
        let receipt = match client
            .execute(JobStoreRequest::Submit {
                owner: owner.clone(),
                key: "job-1".into(),
                work: Work::Sum { through: 10 },
            })
            .unwrap()
        {
            JobStoreResponse::Submitted(r) => r,
            other => panic!("unexpected response: {other:?}"),
        };

        let worker_provider = Transient::new(worker_recipe.bind(Arc::clone(&store)));
        let worker = worker_provider.acquire().unwrap().into_inner();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let status = store.status(&owner, receipt.id).unwrap();
            if let State::Succeeded { result } = status.state {
                assert_eq!(result, 55);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "worker timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        worker.shutdown().unwrap();

        // Also verify register_with uniform Factory<T> bundle.
        let mem = Arc::new(MemoryJobStore::new(16));
        let single = Registry::new()
            .register(register_with(Config::default(), mem).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), gf) = single.into_factories();
        let io_client = Singleton::new(gf.store.create().unwrap());
        assert!(matches!(
            io_client
                .acquire()
                .unwrap()
                .execute(JobStoreRequest::Submit {
                    owner,
                    key: "job-2".into(),
                    work: Work::Sum { through: 4 },
                })
                .unwrap(),
            JobStoreResponse::Submitted(_)
        ));
    }
}
