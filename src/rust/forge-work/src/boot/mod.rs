//! Standard `boot` module for `forge-work`.
//!
//! Owns the `forge.work.store` and `forge.work.external` binding constants,
//! stages `WorkCatalogFactory` and `WorkServiceRecipe` into a `PreparedGroup`,
//! separates `Bridge` route mounting (`mount_routes`) from startup staging,
//! and exposes in-memory doubles under `boot::memory`.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::catalog::{ProjectCatalog, WorkCatalog};
use crate::work_error::WorkError;
use crate::work_payload::WorkPayload;
use crate::work_response::{WorkContext, WorkResponse};
use crate::work_service::{work_bridge, WorkBridge};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::bridge::RegistryBuilder;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::Value;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use uuid::Uuid;

pub const GROUP_ID: &str = "forge.work";
pub const CATALOG_BINDING: &str = "forge.work.catalog";
pub const SERVICE_BINDING: &str = "forge.work.service";

/// Upstream store binding owned by `forge-work` and provided by `forge-postgres`
/// (or `boot::memory` in tests).
pub const STORE_BINDING: &str = "forge.work.store";

/// Upstream external workflow binding owned by `forge-work` and provided by
/// `forge-postgres` (or `boot::memory` in tests).
pub const EXTERNAL_BINDING: &str = "forge.work.external";

/// Typed `IoClient` request contract for the work store boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkStoreRequest {
    Ping,
    GetTask {
        project_alias: String,
        task_id: Uuid,
    },
    ListTasks {
        project_alias: String,
        limit: i64,
    },
}

/// Typed `IoClient` response contract for the work store boundary.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkStoreResponse {
    Ready,
    Task(Value),
    Tasks(Vec<Value>),
}

/// Typed `IoClient` request contract for the external workflow boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkExternalRequest {
    Ping,
    LookupOverride {
        project_alias: String,
        workflow_id: Uuid,
    },
}

/// Typed `IoClient` response contract for the external workflow boundary.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkExternalResponse {
    Ready,
    Override(Option<Value>),
}

/// Pure startup configuration for `forge-work`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub projects: Vec<ProjectCatalog>,
    pub admission_open: bool,
}

impl Config {
    pub fn new(projects: Vec<ProjectCatalog>) -> Self {
        Self {
            projects,
            admission_open: true,
        }
    }

    /// Pure validation: rejects empty or duplicate project aliases without I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        let mut seen = BTreeSet::new();
        for project in &self.projects {
            let alias = project.alias.trim();
            if alias.is_empty() {
                return Err(BootError::Configuration(
                    "project alias must not be empty".into(),
                ));
            }
            if !seen.insert(alias.to_string()) {
                return Err(BootError::Configuration(format!(
                    "duplicate project alias {alias}"
                )));
            }
        }
        Ok(())
    }
}

/// Typed startup error preserving configuration, registration, and construction failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "work configuration error: {msg}"),
            Self::Registration(err) => write!(f, "work registration error: {err}"),
            Self::Construction(msg) => write!(f, "work construction error: {msg}"),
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

/// Factory building the frozen `WorkCatalog` from validated startup projects.
#[derive(Clone, Debug)]
pub struct WorkCatalogFactory {
    projects: Vec<ProjectCatalog>,
}

impl WorkCatalogFactory {
    pub fn new(projects: Vec<ProjectCatalog>) -> Self {
        Self { projects }
    }
}

impl Factory<WorkCatalog> for WorkCatalogFactory {
    type Error = BootError;

    fn create(&self) -> Result<WorkCatalog, Self::Error> {
        Ok(WorkCatalog::new(self.projects.clone()))
    }
}

/// Bound work service holding the frozen catalog and upstream `IoClient` handles.
#[derive(Clone, Debug)]
pub struct WorkService<S, E> {
    pub catalog: WorkCatalog,
    pub store: S,
    pub external: E,
    pub admission_open: bool,
}

impl<S, E> WorkService<S, E>
where
    S: IoClient<Request = WorkStoreRequest, Response = WorkStoreResponse, Error = WorkError>,
    E: IoClient<Request = WorkExternalRequest, Response = WorkExternalResponse, Error = WorkError>,
{
    /// Verify upstream connectivity through both bound `IoClient` ports.
    pub fn check_readiness(&self) -> Result<(), WorkError> {
        self.store.execute(WorkStoreRequest::Ping)?;
        self.external.execute(WorkExternalRequest::Ping)?;
        Ok(())
    }
}

/// 2-stage recipe for `WorkService`; bound post-freeze to upstream store and external clients.
#[derive(Clone, Debug)]
pub struct WorkServiceRecipe {
    projects: Vec<ProjectCatalog>,
    admission_open: bool,
}

impl WorkServiceRecipe {
    pub fn bind<S, E>(self, store_client: S, external_client: E) -> WorkServiceFactory<S, E>
    where
        S: IoClient<Request = WorkStoreRequest, Response = WorkStoreResponse, Error = WorkError>
            + Clone,
        E: IoClient<
                Request = WorkExternalRequest,
                Response = WorkExternalResponse,
                Error = WorkError,
            > + Clone,
    {
        WorkServiceFactory {
            projects: self.projects,
            admission_open: self.admission_open,
            store_client,
            external_client,
        }
    }
}

/// Repeatable `Factory` producing a ready `WorkService<S, E>` after readiness verification.
#[derive(Clone, Debug)]
pub struct WorkServiceFactory<S, E> {
    projects: Vec<ProjectCatalog>,
    admission_open: bool,
    store_client: S,
    external_client: E,
}

impl<S, E> Factory<WorkService<S, E>> for WorkServiceFactory<S, E>
where
    S: IoClient<Request = WorkStoreRequest, Response = WorkStoreResponse, Error = WorkError>
        + Clone,
    E: IoClient<Request = WorkExternalRequest, Response = WorkExternalResponse, Error = WorkError>
        + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<WorkService<S, E>, Self::Error> {
        let service = WorkService {
            catalog: WorkCatalog::new(self.projects.clone()),
            store: self.store_client.clone(),
            external: self.external_client.clone(),
            admission_open: self.admission_open,
        };
        service
            .check_readiness()
            .map_err(|err| BootError::Construction(format!("{err:?}")))?;
        Ok(service)
    }
}

/// Cohesive factory bundle returned by `Frozen::into_factories()` for `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub catalog: WorkCatalogFactory,
    pub service: WorkServiceRecipe,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>` for uniform `Singleton` / `Transient` wrapping.
#[derive(Clone, Debug)]
pub struct GenericFactories<S, E> {
    pub catalog: WorkCatalogFactory,
    pub service: WorkServiceFactory<S, E>,
}

/// Effect-free production registrar for `forge-work`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[CATALOG_BINDING, SERVICE_BINDING],
        &[STORE_BINDING, EXTERNAL_BINDING],
        Factories {
            catalog: WorkCatalogFactory::new(config.projects.clone()),
            service: WorkServiceRecipe {
                projects: config.projects,
                admission_open: config.admission_open,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected store/external `IoClient` doubles.
pub fn register_with<S, E>(
    config: Config,
    store_client: S,
    external_client: E,
) -> Result<PreparedGroup<GenericFactories<S, E>>, BootError>
where
    S: IoClient<Request = WorkStoreRequest, Response = WorkStoreResponse, Error = WorkError>
        + Clone,
    E: IoClient<Request = WorkExternalRequest, Response = WorkExternalResponse, Error = WorkError>
        + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[CATALOG_BINDING, SERVICE_BINDING],
        &[],
        GenericFactories {
            catalog: WorkCatalogFactory::new(config.projects.clone()),
            service: WorkServiceFactory {
                projects: config.projects,
                admission_open: config.admission_open,
                store_client,
                external_client,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Backward-compatible standalone catalog registrar.
pub fn register_catalog(
    projects: Vec<ProjectCatalog>,
) -> Result<PreparedGroup<WorkCatalogFactory>, RegistrationError> {
    PreparedGroup::new(
        "forge.work.catalog",
        &[CATALOG_BINDING],
        &[],
        WorkCatalogFactory::new(projects),
    )
}

/// Mount all 15 work routes onto a `RegistryBuilder` strictly separate from
/// startup `PreparedGroup` staging (runs after `Registry::freeze()` and `create()`).
pub fn mount_routes(
    builder: &mut RegistryBuilder<
        'static,
        WorkPayload,
        WorkContext<'static>,
        WorkResponse,
        WorkError,
    >,
) -> Result<(), WorkError> {
    crate::routes_read::register_reads(builder)?;
    crate::routes_admission::register_admission(builder)?;
    crate::routes_decision::register_decision(builder)?;
    Ok(())
}

/// Build the frozen `WorkBridge` after `Registry::freeze()` and factory creation.
pub fn build_bridge() -> Result<WorkBridge<'static>, WorkError> {
    work_bridge()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{FakeCatalog, FakeExternalClient, FakeStoreClient, MemorySeed};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use serde_json::json;

    // Conformance Test 1: register() performs zero I/O (failing client passes register, fails at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let dup_cfg = Config::new(vec![
            FakeCatalog::sample_project("homelab"),
            FakeCatalog::sample_project("homelab"),
        ]);
        assert!(matches!(
            register(dup_cfg),
            Err(BootError::Configuration(_))
        ));

        let failing_store = FakeStoreClient::failing("dead endpoint");
        let group = register_with(
            Config::new(vec![FakeCatalog::sample_project("homelab")]),
            failing_store.clone(),
            FakeExternalClient::ready(),
        )
        .expect("register_with must not call store client");
        assert_eq!(failing_store.call_count(), 0);

        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), factories) = frozen.into_factories();
        let err = factories
            .service
            .create()
            .expect_err("create must fail when upstream store ping fails");
        assert!(matches!(err, BootError::Construction(_)));
        assert_eq!(failing_store.call_count(), 1);
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
        let reg = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .register(register(cfg.clone()).unwrap())
            .unwrap();

        let dup = reg
            .register(register(cfg).unwrap())
            .expect_err("duplicate work group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 2);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.work.conflict", &[SERVICE_BINDING], &[], ()).unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: SERVICE_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        assert_eq!(conflict.original().group_count(), 2);
        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        assert_eq!(frozen.group_count(), 2);
    }

    // Conformance Test 3: missing or misordered requires fails at Registry::freeze()
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
        let missing = Registry::new()
            .register(register(cfg.clone()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("missing store/external bindings must fail freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
        ));

        let misordered = Registry::new()
            .register(register(cfg).unwrap())
            .unwrap()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered upstream group must fail freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let task_id = Uuid::new_v4();
        let seed = MemorySeed::default();
        seed.store.seed_task(
            task_id,
            json!({"task_id": task_id.to_string(), "status": "queued"}),
        );

        let cfg = Config::new(vec![FakeCatalog::sample_project("homelab")]);
        let frozen = Registry::new()
            .register(memory::register(seed).unwrap())
            .unwrap()
            .register(register(cfg).unwrap())
            .unwrap()
            .freeze()
            .unwrap();

        let (((), up), work_factories) = frozen.into_factories();
        let store = up.store.create().unwrap();
        let external = up.external.create().unwrap();

        let catalog_provider = Transient::new(work_factories.catalog);
        let catalog = catalog_provider.acquire().unwrap();
        assert!(catalog.project("homelab").is_some());

        let service_provider = Singleton::new(
            work_factories
                .service
                .bind(store, external)
                .create()
                .unwrap(),
        );
        let service = service_provider.acquire().unwrap();
        let resp = service
            .store
            .execute(WorkStoreRequest::GetTask {
                project_alias: "homelab".into(),
                task_id,
            })
            .unwrap();
        assert!(matches!(resp, WorkStoreResponse::Task(v) if v["status"] == "queued"));
        assert!(build_bridge().is_ok());
    }
}
