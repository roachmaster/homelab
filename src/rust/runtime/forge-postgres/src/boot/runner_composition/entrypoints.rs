//! Builds the work, drive-packet, and usage service entry points from selected PostgreSQL ports.

use super::{
    ChannelExternalControl, ChannelNativeControl, PgPolicyIdentity, PgWorkCatalog,
    WorkflowThreadStart,
};

use std::collections::BTreeSet;
use std::sync::Arc;

use forge_work::drive_packet::DrivePacketService;
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_api::{ExternalControlPort, WorkApiService};
use forge_work::work_config::WorkApiConfig;
use forge_work::work_error::WorkError;
use forge_work::workflow_policy::CatalogProfile;

use crate::boot::{work_store::pg_work_store_with_transactions, DatabaseSessionFactory};
use crate::config::PgConfig;
use crate::dao::{catalog::CatalogDao, kernel_store::PgKernelStore, WorkflowTransactions};
use crate::manager::{bridge_catalog, profile_label};
use crate::worker_composition::passfile_password;

const RUNNER_DB_HOST: &str = "/var/run/postgresql";
const RUNNER_DB_NAME: &str = "forge_agent";

/// The runner's database config: Python's queue_store.connect
/// direct arm (socket dir, forge_agent) with the process user
/// and the libpq passfile password.
pub fn runner_pg_config(owner: &str) -> Result<PgConfig, String> {
    let user = std::env::var("PGUSER")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            nix::unistd::User::from_uid(nix::unistd::getuid())
                .ok()
                .flatten()
                .map(|user| user.name)
        })
        .ok_or("Unable to determine the runner database user")?;
    let home = std::env::var("HOME").unwrap_or_default();
    let passfile = std::path::Path::new(&home).join(".pgpass");
    let password = if passfile.exists() {
        passfile_password(&passfile, RUNNER_DB_HOST, 5432, RUNNER_DB_NAME, &user)
    } else {
        None
    };
    Ok(PgConfig {
        host: RUNNER_DB_HOST.to_string(),
        port: 5432,
        dbname: RUNNER_DB_NAME.to_string(),
        user,
        password,
        owner: owner.to_string(),
        connect_timeout: std::time::Duration::from_secs(4),
        statement_timeout: std::time::Duration::from_secs(10),
    })
}

pub(super) fn coordinator_config(
    config: &WorkApiConfig,
) -> forge_work::workflow::CoordinatorConfig {
    forge_work::workflow::CoordinatorConfig {
        owner: config.owner.clone(),
        allowed_projects: config.allowed_projects.clone(),
        allowed_modes: config.allowed_modes.clone(),
        max_pending: config.max_pending,
        profiles: config
            .profiles
            .iter()
            .map(|profile| {
                (
                    profile.alias.clone(),
                    CatalogProfile {
                        execution_enabled: profile.execution_enabled,
                        backend: profile.backend.clone(),
                        model: profile.model.clone(),
                        backup_models: profile.backup_models.clone(),
                        quota_handoff_profile: profile.quota_handoff_profile.clone(),
                    },
                )
            })
            .collect(),
        project_workflows: config.project_workflows.clone(),
        repair_policy: config.repair_policy.clone(),
        workflow_policy_compatibility: config.workflow_policy_compatibility.clone(),
    }
}

// ---------------------------------------------------------------------
// Service factory (WorkServiceFactory.create)
// ---------------------------------------------------------------------

pub struct RunnerWork {
    pub service: Arc<WorkApiService>,
    pub workflow_thread: WorkflowThreadStart,
}

pub fn create_work_service(config: &WorkApiConfig, pg: &PgConfig) -> Result<RunnerWork, WorkError> {
    create_work_service_with(config, DatabaseSessionFactory::new(pg.clone()))
}

/// Build the runner and its coordinator from one selected session factory.
pub fn create_work_service_with(
    config: &WorkApiConfig,
    sessions: DatabaseSessionFactory,
) -> Result<RunnerWork, WorkError> {
    let pg = sessions.config();
    if config.owner != pg.owner {
        return Err(WorkError::store("Runner database owner mismatch"));
    }
    let kernel_dual_write = sessions.is_kernel_dual_write();
    let (sender, receiver) = std::sync::mpsc::channel();
    let has_external_workflows = !config.external_workflows.is_empty();
    let external_control: Option<Arc<dyn ExternalControlPort + Send + Sync>> =
        if has_external_workflows {
            Some(Arc::new(ChannelExternalControl {
                sender: sender.clone(),
            }))
        } else {
            None
        };
    let database = Arc::new(sessions.clone());
    let store = || {
        pg_work_store_with_transactions(config, pg, database.clone())
            .map(|s| s.with_kernel_dual_write(kernel_dual_write))
    };
    let work = Arc::new(store()?);
    let catalog_port = PgWorkCatalog {
        dao: CatalogDao::new(database.clone()),
        transactions: WorkflowTransactions::new(database.clone()),
        owner: config.owner.clone(),
        has_external_profiles: config.profiles.iter().any(|p| p.is_external()),
        delivery_enabled: config.delivery_enabled,
        retry_events: true,
    };
    let service = WorkApiService::new(
        config.clone(),
        work.clone(),
        work.clone(),
        work,
        Arc::new(catalog_port),
        bridge_catalog(config),
        external_control,
        Some(Arc::new(ChannelNativeControl {
            sender,
            owner: config.owner.clone(),
        })),
        Arc::new(PgPolicyIdentity { store: store()? }),
    )?;
    Ok(RunnerWork {
        service: Arc::new(service),
        workflow_thread: WorkflowThreadStart {
            config: config.clone(),
            sessions,
            receiver,
        },
    })
}

/// Build the runner's `drive.packet.notify` capability service over `PgKernelStore`
/// scoped to `VisibilityBoundary::External`.
pub fn create_drive_packet_service(
    config: &WorkApiConfig,
    pg: &PgConfig,
) -> Result<DrivePacketService<PgKernelStore>, WorkError> {
    if config.owner != pg.owner {
        return Err(WorkError::store("Runner database owner mismatch"));
    }
    pg.validate()
        .map_err(|e| WorkError::store(format!("invalid runner PgConfig: {e}")))?;
    let allowed: BTreeSet<String> = config.allowed_projects.iter().cloned().collect();
    let store = PgKernelStore::new(pg.clone(), VisibilityBoundary::External)
        .with_principal_enforcement(true);
    DrivePacketService::new(config.owner.clone(), allowed, store)
        .map_err(|e| WorkError::store(e.to_string()))
}

// ---------------------------------------------------------------------
// Usage service (UsageServiceFactory over the Pg store)
// ---------------------------------------------------------------------

pub fn create_usage_service(
    config: &WorkApiConfig,
    pg: &PgConfig,
) -> Result<Option<forge_usage::api::UsageService>, String> {
    create_usage_service_with(config, DatabaseSessionFactory::new(pg.clone()))
}

pub fn create_usage_service_with(
    config: &WorkApiConfig,
    sessions: DatabaseSessionFactory,
) -> Result<Option<forge_usage::api::UsageService>, String> {
    let usage_config = forge_usage::store::UsageConfig {
        owner: config.owner.clone(),
        allowed_projects: config.allowed_projects.clone(),
        profiles: config
            .profiles
            .iter()
            .map(|profile| {
                (
                    profile.alias.clone(),
                    forge_usage::store::UsageProfileInfo {
                        label: profile_label(config, &profile.alias),
                        backend: profile.backend.clone(),
                        model: profile.model.clone(),
                    },
                )
            })
            .collect(),
    };
    let factory = forge_usage::api::UsageServiceFactory::new(
        Some(usage_config),
        Some(Arc::new(move |config: &forge_usage::store::UsageConfig| {
            let port = crate::usage_store_adapter::PgUsageStore::with_sessions(sessions.clone());
            Arc::new(
                forge_usage::store::UsageStore::new(config.clone(), Arc::new(port), 900, 15)
                    .expect("usage store"),
            ) as Arc<dyn forge_usage::store::UsageReadStore>
        })),
    )?;
    factory.create()
}
