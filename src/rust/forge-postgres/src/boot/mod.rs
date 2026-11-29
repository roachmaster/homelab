//! Standard `boot` module for `forge-postgres`.
//!
//! Unifies `registrar.rs` and `proxy/store.rs`, provides all upstream store
//! bindings owned by `forge-work`, `forge-work-worker`, `forge-work-publication`,
//! `forge-usage`, and `forge-jenkins`, exposes `Factory` impls for every store
//! adapter, wraps proof/candidate filesystem reads behind `ProofFsRequest`
//! `IoClient`, and exports in-memory doubles under `boot::memory`.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::client::PgSession;
use crate::config::PgConfig;
use crate::delivery_workers_adapter::PgDeliveryWorkers;
use crate::factory::PgSessionFactory;
use crate::gpu_adapter::DirectGpuStore;
use crate::jenkins_store_adapter::PgJenkinsStore;
use crate::proxy::store::{Proxy, ProxyFactory};
use crate::proxy::ProxyConfig;
use crate::publication_store_adapter::PgPublicationStore;
use crate::review_store::PgReviewStore;
use crate::usage_store_adapter::PgUsageStore;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_jenkins::config::JenkinsConfig;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};

pub const GROUP_ID: &str = "forge.postgres";
pub const WORKER_SESSION_BINDING: &str = "forge.postgres.worker_session";
pub const RECONCILER_SESSION_BINDING: &str = "forge.postgres.reconciler_session";
pub const PROXY_BINDING: &str = "forge.postgres.proxy";
pub const FS_BINDING: &str = "forge.postgres.fs";

/// Store bindings owned by upstream capability crates and provided by `forge-postgres`.
pub const WORK_STORE_BINDING: &str = forge_work::boot::STORE_BINDING;
pub const WORK_EXTERNAL_BINDING: &str = forge_work::boot::EXTERNAL_BINDING;
pub const WORKER_STORE_BINDING: &str = forge_work_worker::boot::STORE_BINDING;
pub const PUBLICATION_STORE_BINDING: &str = forge_work_publication::boot::STORE_BINDING;
pub const JENKINS_STORE_BINDING: &str = forge_jenkins::boot::STORE_BINDING;
pub const USAGE_STORE_BINDING: &str = forge_usage::boot::STORE_BINDING;

/// Prepared filesystem read/write request for `candidate_source` and `model_route_proofs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofFsRequest {
    ReadBytes(PathBuf),
    WriteBytes { path: PathBuf, bytes: Vec<u8> },
}

/// Typed outcome from a `ProofFsRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofFsResponse {
    Bytes(Vec<u8>),
    Written,
}

/// Production filesystem `IoClient` rooted at the configured proof/candidate state directory.
#[derive(Clone, Debug)]
pub struct SystemProofFs {
    root: PathBuf,
}

impl SystemProofFs {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }
}

impl IoClient for SystemProofFs {
    type Request = ProofFsRequest;
    type Response = ProofFsResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            ProofFsRequest::ReadBytes(path) => std::fs::read(&path)
                .map(ProofFsResponse::Bytes)
                .map_err(|err| BootError::Construction(format!("read {}: {err}", path.display()))),
            ProofFsRequest::WriteBytes { path, bytes } => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| {
                        BootError::Construction(format!("mkdir {}: {err}", parent.display()))
                    })?;
                }
                std::fs::write(&path, bytes)
                    .map(|()| ProofFsResponse::Written)
                    .map_err(|err| {
                        BootError::Construction(format!("write {}: {err}", path.display()))
                    })
            }
        }
    }
}

/// Pure startup configuration for `forge-postgres`.
#[derive(Clone)]
pub struct Config {
    pub worker: PgConfig,
    pub reconciler: PgConfig,
    pub allowed_projects: Vec<String>,
    pub max_pending: i64,
    pub repair_policy: ReviewPolicy,
    pub proof_root: PathBuf,
    pub jenkins: Option<JenkinsConfig>,
    pub proxy: Option<ProxyConfig>,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("worker", &self.worker)
            .field("reconciler", &self.reconciler)
            .field("allowed_projects", &self.allowed_projects)
            .field("max_pending", &self.max_pending)
            .field("repair_policy", &self.repair_policy)
            .field("proof_root", &self.proof_root)
            .field("jenkins", &self.jenkins.as_ref().map(|_| "<configured>"))
            .field("proxy", &self.proxy.as_ref().map(|_| "<configured>"))
            .finish()
    }
}

impl Config {
    pub fn new(owner: impl Into<String>) -> Self {
        let owner = owner.into();
        let worker = PgConfig::new(owner.clone());
        let mut reconciler = PgConfig::new(owner);
        reconciler.user = "forge_coding_reconciler".to_string();
        Self {
            worker,
            reconciler,
            allowed_projects: vec!["homelab".to_string()],
            max_pending: 64,
            repair_policy: ReviewPolicy::agent_defaults(),
            proof_root: PathBuf::from("/var/lib/forge/proofs"),
            jenkins: None,
            proxy: None,
        }
    }

    /// Pure configuration validation without connecting to PostgreSQL or touching disk.
    pub fn validate(&self) -> Result<(), BootError> {
        self.worker
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        self.reconciler
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        if self.max_pending <= 0 {
            return Err(BootError::Configuration(
                "max_pending must be positive".into(),
            ));
        }
        if !self.proof_root.is_absolute()
            || self.proof_root.as_os_str().is_empty()
            || self
                .proof_root
                .components()
                .any(|c| c == Component::ParentDir)
        {
            return Err(BootError::Configuration(
                "proof_root must be an absolute path without parent segments".into(),
            ));
        }
        Ok(())
    }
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
            Self::Configuration(msg) => write!(f, "postgres configuration error: {msg}"),
            Self::Registration(err) => write!(f, "postgres registration error: {err}"),
            Self::Construction(msg) => write!(f, "postgres construction error: {msg}"),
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

/// Repeatable `Factory` for a PostgreSQL session returning `BootError`.
#[derive(Clone, Debug)]
pub struct SessionFactory {
    config: PgConfig,
}

impl SessionFactory {
    pub fn config(&self) -> &PgConfig {
        &self.config
    }
}

impl Factory<PgSession> for SessionFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgSession, Self::Error> {
        PgSessionFactory::new(self.config.clone())
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))
    }
}

/// Repeatable `Factory` for `PgWorkStore`.
#[derive(Clone, Debug)]
pub struct WorkStoreFactory {
    config: PgConfig,
    allowed_projects: Vec<String>,
    max_pending: i64,
    repair_policy: ReviewPolicy,
}

impl Factory<PgWorkStore> for WorkStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgWorkStore, Self::Error> {
        Ok(PgWorkStore::new(
            PgSessionFactory::new(self.config.clone()),
            self.config.owner.clone(),
            self.allowed_projects.clone(),
            self.max_pending,
            self.repair_policy.clone(),
        ))
    }
}

/// Repeatable `Factory` for `PgPublicationStore`.
#[derive(Clone, Debug)]
pub struct PublicationStoreFactory {
    config: PgConfig,
}

impl Factory<PgPublicationStore> for PublicationStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgPublicationStore, Self::Error> {
        Ok(PgPublicationStore::new(self.config.clone()))
    }
}

/// Repeatable `Factory` for `PgDeliveryWorkers`.
#[derive(Clone, Debug)]
pub struct DeliveryStoreFactory {
    config: PgConfig,
}

impl Factory<PgDeliveryWorkers> for DeliveryStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgDeliveryWorkers, Self::Error> {
        Ok(PgDeliveryWorkers::new(self.config.clone()))
    }
}

/// Repeatable `Factory` for `PgReviewStore`.
#[derive(Clone, Debug)]
pub struct ReviewStoreFactory {
    config: PgConfig,
}

impl Factory<PgReviewStore> for ReviewStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgReviewStore, Self::Error> {
        Ok(PgReviewStore::new(PgSessionFactory::new(
            self.config.clone(),
        )))
    }
}

/// Repeatable `Factory` for `DirectGpuStore`.
#[derive(Clone, Debug)]
pub struct GpuStoreFactory {
    config: PgConfig,
}

impl Factory<DirectGpuStore> for GpuStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<DirectGpuStore, Self::Error> {
        Ok(DirectGpuStore::new(self.config.clone()))
    }
}

/// Repeatable `Factory` for `PgUsageStore`.
#[derive(Clone, Debug)]
pub struct UsageStoreFactory {
    config: PgConfig,
}

impl Factory<PgUsageStore> for UsageStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgUsageStore, Self::Error> {
        Ok(PgUsageStore::new(self.config.clone()))
    }
}

/// Repeatable `Factory` for `PgJenkinsStore`.
#[derive(Clone, Debug)]
pub struct JenkinsStoreFactory {
    jenkins: JenkinsConfig,
    pg: PgConfig,
}

impl Factory<PgJenkinsStore> for JenkinsStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgJenkinsStore, Self::Error> {
        Ok(PgJenkinsStore::new(self.jenkins.clone(), self.pg.clone()))
    }
}

/// Repeatable `Factory` for `Proxy` returning `BootError`.
#[derive(Clone)]
pub struct ProxyBootFactory {
    config: ProxyConfig,
}

impl Factory<Proxy> for ProxyBootFactory {
    type Error = BootError;

    fn create(&self) -> Result<Proxy, Self::Error> {
        ProxyFactory::new(self.config.clone())
            .create()
            .map_err(|err| BootError::Construction(format!("{err:?}")))
    }
}

/// Repeatable `Factory` for `SystemProofFs`.
///
/// Verifies `proof_root` exists as a non-symlink directory only at `create()`.
#[derive(Clone, Debug)]
pub struct ProofFsFactory {
    root: PathBuf,
}

impl Factory<SystemProofFs> for ProofFsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemProofFs, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.root).map_err(|err| {
            BootError::Construction(format!(
                "proof_root {} unavailable: {err}",
                self.root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "proof_root {} must be a real directory",
                self.root.display()
            )));
        }
        Ok(SystemProofFs::new(self.root.clone()))
    }
}

/// Generic repeatable `Factory` for caller-injected `IoClient` doubles.
#[derive(Clone, Debug)]
pub struct InjectedFactory<T> {
    value: T,
}

impl<T: Clone> Factory<T> for InjectedFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.value.clone())
    }
}

/// Cohesive factory bundle returned by `Frozen::into_factories()` for `boot::register`.
pub struct Factories {
    pub worker_session: SessionFactory,
    pub reconciler_session: SessionFactory,
    pub work_store: WorkStoreFactory,
    pub publication_store: PublicationStoreFactory,
    pub delivery_store: DeliveryStoreFactory,
    pub review_store: ReviewStoreFactory,
    pub gpu_store: GpuStoreFactory,
    pub usage_store: UsageStoreFactory,
    pub jenkins_store: Option<JenkinsStoreFactory>,
    pub proxy: Option<ProxyBootFactory>,
    pub fs: ProofFsFactory,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<F> {
    pub fs: InjectedFactory<F>,
}

/// Effect-free production registrar for `forge-postgres`.
///
/// Declares all PostgreSQL session, proxy, FS, and upstream domain store
/// bindings with `requires: &[]`. Performs zero network or filesystem I/O.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    let jenkins_store = config.jenkins.map(|jenkins| JenkinsStoreFactory {
        jenkins,
        pg: config.reconciler.clone(),
    });
    let proxy = config.proxy.map(|cfg| ProxyBootFactory { config: cfg });
    PreparedGroup::new(
        GROUP_ID,
        &[
            WORKER_SESSION_BINDING,
            RECONCILER_SESSION_BINDING,
            PROXY_BINDING,
            FS_BINDING,
            WORK_STORE_BINDING,
            WORK_EXTERNAL_BINDING,
            WORKER_STORE_BINDING,
            PUBLICATION_STORE_BINDING,
            JENKINS_STORE_BINDING,
            USAGE_STORE_BINDING,
        ],
        &[],
        Factories {
            worker_session: SessionFactory {
                config: config.worker,
            },
            reconciler_session: SessionFactory {
                config: config.reconciler.clone(),
            },
            work_store: WorkStoreFactory {
                config: config.reconciler.clone(),
                allowed_projects: config.allowed_projects,
                max_pending: config.max_pending,
                repair_policy: config.repair_policy,
            },
            publication_store: PublicationStoreFactory {
                config: config.reconciler.clone(),
            },
            delivery_store: DeliveryStoreFactory {
                config: config.reconciler.clone(),
            },
            review_store: ReviewStoreFactory {
                config: config.reconciler.clone(),
            },
            gpu_store: GpuStoreFactory {
                config: config.reconciler.clone(),
            },
            usage_store: UsageStoreFactory {
                config: config.reconciler,
            },
            jenkins_store,
            proxy,
            fs: ProofFsFactory {
                root: config.proof_root,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting an injected `ProofFsRequest` `IoClient` double.
pub fn register_with<F>(
    config: Config,
    fs: F,
) -> Result<PreparedGroup<GenericFactories<F>>, BootError>
where
    F: IoClient<Request = ProofFsRequest, Response = ProofFsResponse, Error = BootError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            WORKER_SESSION_BINDING,
            RECONCILER_SESSION_BINDING,
            PROXY_BINDING,
            FS_BINDING,
            WORK_STORE_BINDING,
            WORK_EXTERNAL_BINDING,
            WORKER_STORE_BINDING,
            PUBLICATION_STORE_BINDING,
            JENKINS_STORE_BINDING,
            USAGE_STORE_BINDING,
        ],
        &[],
        GenericFactories {
            fs: InjectedFactory { value: fs },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemoryProofFs, MemorySeed};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton};

    // Conformance Test 1: register() performs zero I/O (bad paths/dead endpoints pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let mut bad = Config::new("leonardo");
        bad.max_pending = 0;
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let mut cfg = Config::new("leonardo");
        cfg.proof_root = PathBuf::from("/nonexistent/forge-postgres-proofs");
        let group = register(cfg).expect("register succeeds without touching PG or disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register(Config::new("leonardo")).unwrap())
            .unwrap();
        let dup = reg
            .register(register(Config::new("leonardo")).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.postgres.conflict", &[WORK_STORE_BINDING], &[], ())
                    .unwrap(),
            )
            .expect_err("conflicting store binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: WORK_STORE_BINDING.into(),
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

    // Conformance Test 3: downstream consumer requiring forge-postgres bindings fails if missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.postgres.test_consumer",
                &["forge.postgres.test_consumer.out"],
                &[WORK_STORE_BINDING, WORKER_STORE_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing postgres bindings fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { .. }
        ));

        let misordered = Registry::new()
            .register(consumer())
            .unwrap()
            .register(register(Config::new("leonardo")).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered postgres group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory double
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let fs = MemoryProofFs::new();
        let frozen = Registry::new()
            .register(register_with(Config::new("leonardo"), fs).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();
        let fs_prov = Singleton::new(f.fs.create().unwrap());
        let client = fs_prov.acquire().unwrap();
        let path = PathBuf::from("/var/lib/forge/proofs/route.json");
        client
            .execute(ProofFsRequest::WriteBytes {
                path: path.clone(),
                bytes: b"{\"proof\":true}".to_vec(),
            })
            .unwrap();
        let out = client.execute(ProofFsRequest::ReadBytes(path)).unwrap();
        assert_eq!(out, ProofFsResponse::Bytes(b"{\"proof\":true}".to_vec()));

        let mem_frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem_frozen.group_count(), 1);
    }
}
