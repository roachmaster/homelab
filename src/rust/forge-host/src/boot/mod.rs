//! L4 composition root `boot` module for `forge-host`.
//!
//! Stages every upstream capability crate's `boot::register(...)` into a single
//! `forge_core::bootstrap::Registry`, validates ordering and completeness at
//! `Registry::freeze()`, unpacks `into_factories()` in declared order, binds
//! 2-stage recipes, wraps handles in `Singleton` / `Transient` providers, and
//! drops all partial instances if any `create()` fails so no partial host is
//! ever published.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::provider::{Factory, Singleton, Transient};
use forge_jenkins::boot as jenkins_boot;
use forge_jenkins::boot::{TcpDispatchIoClient, CLIENT_BINDING as JENKINS_CLIENT_BINDING};
use forge_postgres::boot as postgres_boot;
use forge_postgres::boot::{
    DeliveryStoreFactory, GpuStoreFactory, PublicationStoreFactory, SessionFactory,
    UsageStoreFactory, WorkStoreFactory,
    RECONCILER_SESSION_BINDING as PG_RECONCILER_SESSION_BINDING,
    WORKER_SESSION_BINDING as PG_WORKER_SESSION_BINDING,
};
use forge_usage::boot as usage_boot;
use forge_usage::boot::{SystemUsageFs, COLLECTOR_BINDING as USAGE_COLLECTOR_BINDING};
use forge_work::boot as work_boot;
use forge_work::boot::SERVICE_BINDING as WORK_SERVICE_BINDING;
use forge_work::WorkCatalog;
use forge_work_publication::boot as publication_boot;
use forge_work_publication::boot::{
    AstPortFactory, SystemPublicationFs, DELIVERY_BINDING as PUBLICATION_DELIVERY_BINDING,
    MERGE_BINDING as PUBLICATION_MERGE_BINDING,
};
use forge_work_publication::jenkins_observer::IoClientObserverExecute;
use forge_work_worker::boot as worker_boot;
use forge_work_worker::boot::{
    SystemWorkspaceFs, GPU_HTTP_BINDING as WORKER_GPU_HTTP_BINDING,
    WORKER_BINDING as WORKER_HANDLE_BINDING,
};
use forge_work_worker::process_exec::SystemProcessExec;
use std::error::Error;
use std::fmt;

pub const GROUP_ID: &str = "forge.host";
pub const CODING_WORKER_BINDING: &str = "forge.host.coding_worker";
pub const RUNNER_BINDING: &str = "forge.host.runner";
pub const PUBLICATION_WORKER_BINDING: &str = "forge.host.publication_worker";
pub const EXTERNAL_DELIVERY_BINDING: &str = "forge.host.external_delivery";
pub const GPU_WORKER_BINDING: &str = "forge.host.gpu_worker";

/// Host daemon profiles composed by `forge-host`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DaemonKind {
    CodingWorker,
    Runner,
    PublicationWorker,
    ExternalDelivery,
    GpuWorker,
}

impl DaemonKind {
    pub const fn binding(self) -> &'static str {
        match self {
            Self::CodingWorker => CODING_WORKER_BINDING,
            Self::Runner => RUNNER_BINDING,
            Self::PublicationWorker => PUBLICATION_WORKER_BINDING,
            Self::ExternalDelivery => EXTERNAL_DELIVERY_BINDING,
            Self::GpuWorker => GPU_WORKER_BINDING,
        }
    }

    pub const fn required_bindings(self) -> &'static [&'static str] {
        match self {
            Self::CodingWorker => &[
                PG_WORKER_SESSION_BINDING,
                WORKER_HANDLE_BINDING,
                USAGE_COLLECTOR_BINDING,
            ],
            Self::Runner => &[
                PG_RECONCILER_SESSION_BINDING,
                WORK_SERVICE_BINDING,
                JENKINS_CLIENT_BINDING,
                USAGE_COLLECTOR_BINDING,
            ],
            Self::PublicationWorker => &[
                PG_RECONCILER_SESSION_BINDING,
                PUBLICATION_DELIVERY_BINDING,
                PUBLICATION_MERGE_BINDING,
            ],
            Self::ExternalDelivery => &[
                PG_RECONCILER_SESSION_BINDING,
                PUBLICATION_DELIVERY_BINDING,
                JENKINS_CLIENT_BINDING,
            ],
            Self::GpuWorker => &[PG_WORKER_SESSION_BINDING, WORKER_GPU_HTTP_BINDING],
        }
    }
}

/// Pure host-level composition configuration uniting all upstream crate configs.
#[derive(Clone, Debug)]
pub struct Config {
    pub owner: String,
    pub postgres: postgres_boot::Config,
    pub work: work_boot::Config,
    pub worker: worker_boot::Config,
    pub publication: publication_boot::Config,
    pub jenkins: jenkins_boot::Config,
    pub usage: usage_boot::Config,
}

impl Config {
    /// Pure validation across the host and all upstream capability configs (zero I/O).
    pub fn validate(&self) -> Result<(), BootError> {
        if self.owner.trim().is_empty() {
            return Err(BootError::Configuration("owner must not be empty".into()));
        }
        self.postgres
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        self.work
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        self.worker
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        self.publication
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        self.jenkins
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        self.usage
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        Ok(())
    }
}

/// Typed host composition failure preserving configuration, registration, freeze
/// validation, and post-freeze construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Validation(ValidationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "host configuration error: {msg}"),
            Self::Registration(err) => write!(f, "host registration error: {err}"),
            Self::Validation(err) => write!(f, "host freeze validation error: {err}"),
            Self::Construction(msg) => write!(f, "host construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Validation(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}

/// Repeatable `Factory` producing a validated daemon host descriptor.
#[derive(Clone, Debug)]
pub struct DaemonPlanFactory {
    owner: String,
    daemon: DaemonKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonPlan {
    pub owner: String,
    pub daemon: DaemonKind,
}

impl Factory<DaemonPlan> for DaemonPlanFactory {
    type Error = BootError;

    fn create(&self) -> Result<DaemonPlan, Self::Error> {
        Ok(DaemonPlan {
            owner: self.owner.clone(),
            daemon: self.daemon,
        })
    }
}

/// Cohesive host factory bundle returned by `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub coding_worker: DaemonPlanFactory,
    pub runner: DaemonPlanFactory,
    pub publication_worker: DaemonPlanFactory,
    pub external_delivery: DaemonPlanFactory,
    pub gpu_worker: DaemonPlanFactory,
}

/// Effect-free registrar for all five `forge-host` daemon bindings requiring all
/// upstream PostgreSQL, work, worker, publication, Jenkins, and usage bindings.
pub fn register(config: &Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            CODING_WORKER_BINDING,
            RUNNER_BINDING,
            PUBLICATION_WORKER_BINDING,
            EXTERNAL_DELIVERY_BINDING,
            GPU_WORKER_BINDING,
        ],
        &[
            PG_WORKER_SESSION_BINDING,
            PG_RECONCILER_SESSION_BINDING,
            WORK_SERVICE_BINDING,
            WORKER_HANDLE_BINDING,
            WORKER_GPU_HTTP_BINDING,
            PUBLICATION_DELIVERY_BINDING,
            PUBLICATION_MERGE_BINDING,
            JENKINS_CLIENT_BINDING,
            USAGE_COLLECTOR_BINDING,
        ],
        Factories {
            coding_worker: DaemonPlanFactory {
                owner: config.owner.clone(),
                daemon: DaemonKind::CodingWorker,
            },
            runner: DaemonPlanFactory {
                owner: config.owner.clone(),
                daemon: DaemonKind::Runner,
            },
            publication_worker: DaemonPlanFactory {
                owner: config.owner.clone(),
                daemon: DaemonKind::PublicationWorker,
            },
            external_delivery: DaemonPlanFactory {
                owner: config.owner.clone(),
                daemon: DaemonKind::ExternalDelivery,
            },
            gpu_worker: DaemonPlanFactory {
                owner: config.owner.clone(),
                daemon: DaemonKind::GpuWorker,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Effect-free registrar for a single host daemon profile requiring only that
/// daemon's upstream capability bindings.
pub fn register_daemon(
    daemon: DaemonKind,
    config: &Config,
) -> Result<PreparedGroup<DaemonPlanFactory>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[daemon.binding()],
        daemon.required_bindings(),
        DaemonPlanFactory {
            owner: config.owner.clone(),
            daemon,
        },
    )
    .map_err(BootError::Registration)
}

/// Assembled L4 `forge-coding-worker` host providers (Singleton/Transient scoped).
pub struct CodingWorkerHost {
    pub plan: DaemonPlan,
    pub worker_session: Transient<SessionFactory>,
    pub usage_store: Transient<UsageStoreFactory>,
    pub usage_fs: Singleton<SystemUsageFs>,
    pub process_exec: Singleton<SystemProcessExec>,
    pub workspace_fs: Singleton<SystemWorkspaceFs>,
}

/// Assembled L4 `forge-runner` host providers (Singleton/Transient scoped).
pub struct RunnerHost {
    pub plan: DaemonPlan,
    pub work_catalog: Singleton<WorkCatalog>,
    pub work_store: Transient<WorkStoreFactory>,
    pub usage_store: Transient<UsageStoreFactory>,
    pub usage_fs: Singleton<SystemUsageFs>,
    pub jenkins_emitter: Singleton<TcpDispatchIoClient>,
}

/// Assembled L4 `forge-publication-worker` host providers (Singleton/Transient scoped).
pub struct PublicationWorkerHost {
    pub plan: DaemonPlan,
    pub publication_store: Transient<PublicationStoreFactory>,
    pub delivery_store: Transient<DeliveryStoreFactory>,
    pub process_exec: Singleton<SystemProcessExec>,
    pub observer_exec: Singleton<IoClientObserverExecute<SystemProcessExec>>,
    pub ast_port: Transient<AstPortFactory>,
    pub publication_fs: Singleton<SystemPublicationFs>,
}

/// Assembled L4 `forge-external-delivery` host providers (Singleton/Transient scoped).
pub struct ExternalDeliveryHost {
    pub plan: DaemonPlan,
    pub delivery_store: Transient<DeliveryStoreFactory>,
    pub process_exec: Singleton<SystemProcessExec>,
    pub observer_exec: Singleton<IoClientObserverExecute<SystemProcessExec>>,
    pub publication_fs: Singleton<SystemPublicationFs>,
}

/// Assembled L4 `forge-gpu-worker` host providers (Singleton/Transient scoped).
pub struct GpuWorkerHost {
    pub plan: DaemonPlan,
    pub gpu_store: Transient<GpuStoreFactory>,
    pub process_exec: Singleton<SystemProcessExec>,
    pub workspace_fs: Singleton<SystemWorkspaceFs>,
}

/// L4 composition root for `forge-coding-worker`.
///
/// Stages `postgres -> usage -> work-worker -> host`, freezes the registry,
/// constructs in declared order, and drops all partial instances on any failure.
pub fn assemble_coding_worker(config: Config) -> Result<CodingWorkerHost, BootError> {
    config.validate()?;
    let host_group = register_daemon(DaemonKind::CodingWorker, &config)?;
    let frozen = Registry::new()
        .register(
            postgres_boot::register(config.postgres)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            usage_boot::register(config.usage)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            worker_boot::register(config.worker)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(host_group)
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .freeze()
        .map_err(|err| BootError::Validation(err.reason().clone()))?;

    let (((((), pg), usage), worker), host) = frozen.into_factories();
    let usage_fs = Singleton::new(
        usage
            .fs
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let process_exec = Singleton::new(
        worker
            .process_exec
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let workspace_fs = Singleton::new(
        worker
            .workspace_fs
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let plan = host.create()?;
    Ok(CodingWorkerHost {
        plan,
        worker_session: Transient::new(pg.worker_session),
        usage_store: Transient::new(pg.usage_store),
        usage_fs,
        process_exec,
        workspace_fs,
    })
}

/// L4 composition root for `forge-runner`.
pub fn assemble_runner(config: Config) -> Result<RunnerHost, BootError> {
    config.validate()?;
    let host_group = register_daemon(DaemonKind::Runner, &config)?;
    let frozen = Registry::new()
        .register(
            postgres_boot::register(config.postgres)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            usage_boot::register(config.usage)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            jenkins_boot::register(config.jenkins)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            work_boot::register(config.work)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(host_group)
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .freeze()
        .map_err(|err| BootError::Validation(err.reason().clone()))?;

    let ((((((), pg), usage), jenkins), work), host) = frozen.into_factories();
    let usage_fs = Singleton::new(
        usage
            .fs
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let jenkins_emitter = Singleton::new(
        jenkins
            .emitter
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let work_catalog = Singleton::new(
        work.catalog
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let plan = host.create()?;
    Ok(RunnerHost {
        plan,
        work_catalog,
        work_store: Transient::new(pg.work_store),
        usage_store: Transient::new(pg.usage_store),
        usage_fs,
        jenkins_emitter,
    })
}

/// L4 composition root for `forge-publication-worker`.
pub fn assemble_publication_worker(config: Config) -> Result<PublicationWorkerHost, BootError> {
    config.validate()?;
    let host_group = register_daemon(DaemonKind::PublicationWorker, &config)?;
    let frozen = Registry::new()
        .register(
            postgres_boot::register(config.postgres)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            usage_boot::register(config.usage)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            jenkins_boot::register(config.jenkins)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            worker_boot::register(config.worker)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            publication_boot::register(config.publication)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(host_group)
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .freeze()
        .map_err(|err| BootError::Validation(err.reason().clone()))?;

    let (((((((), pg), _usage), _jenkins), worker), publication), host) = frozen.into_factories();
    let exec_client = worker
        .process_exec
        .create()
        .map_err(|err| BootError::Construction(err.to_string()))?;
    let observer_exec = Singleton::new(
        publication
            .observer_exec
            .bind(exec_client)
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let publication_fs = Singleton::new(
        publication
            .fs
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let plan = host.create()?;
    Ok(PublicationWorkerHost {
        plan,
        publication_store: Transient::new(pg.publication_store),
        delivery_store: Transient::new(pg.delivery_store),
        process_exec: Singleton::new(exec_client),
        observer_exec,
        ast_port: Transient::new(publication.ast_port),
        publication_fs,
    })
}

/// L4 composition root for `forge-external-delivery`.
pub fn assemble_external_delivery(config: Config) -> Result<ExternalDeliveryHost, BootError> {
    config.validate()?;
    let host_group = register_daemon(DaemonKind::ExternalDelivery, &config)?;
    let frozen = Registry::new()
        .register(
            postgres_boot::register(config.postgres)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            usage_boot::register(config.usage)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            jenkins_boot::register(config.jenkins)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            worker_boot::register(config.worker)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            publication_boot::register(config.publication)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(host_group)
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .freeze()
        .map_err(|err| BootError::Validation(err.reason().clone()))?;

    let (((((((), pg), _usage), _jenkins), worker), publication), host) = frozen.into_factories();
    let exec_client = worker
        .process_exec
        .create()
        .map_err(|err| BootError::Construction(err.to_string()))?;
    let observer_exec = Singleton::new(
        publication
            .observer_exec
            .bind(exec_client)
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let publication_fs = Singleton::new(
        publication
            .fs
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let plan = host.create()?;
    Ok(ExternalDeliveryHost {
        plan,
        delivery_store: Transient::new(pg.delivery_store),
        process_exec: Singleton::new(exec_client),
        observer_exec,
        publication_fs,
    })
}

/// L4 composition root for `forge-gpu-worker`.
pub fn assemble_gpu_worker(config: Config) -> Result<GpuWorkerHost, BootError> {
    config.validate()?;
    let host_group = register_daemon(DaemonKind::GpuWorker, &config)?;
    let frozen = Registry::new()
        .register(
            postgres_boot::register(config.postgres)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            usage_boot::register(config.usage)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(
            worker_boot::register(config.worker)
                .map_err(|err| BootError::Configuration(err.to_string()))?,
        )
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .register(host_group)
        .map_err(|err| BootError::Registration(err.reason().clone()))?
        .freeze()
        .map_err(|err| BootError::Validation(err.reason().clone()))?;

    let (((((), pg), _usage), worker), host) = frozen.into_factories();
    let process_exec = Singleton::new(
        worker
            .process_exec
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let workspace_fs = Singleton::new(
        worker
            .workspace_fs
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))?,
    );
    let plan = host.create()?;
    Ok(GpuWorkerHost {
        plan,
        gpu_store: Transient::new(pg.gpu_store),
        process_exec,
        workspace_fs,
    })
}

#[cfg(test)]
mod tests;
