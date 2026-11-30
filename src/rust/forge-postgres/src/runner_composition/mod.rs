//! Runner host composition (runner.py's build_work_and_usage_
//! services + work_api.WorkServiceFactory): the database config
//! for the runner's fixed direct connection, the work API
//! service over the Pg ports, its catalog and policy-identity
//! ports, the external/native control adapters, the coordinator
//! builder for the background thread, and the usage service.
//!
//! Recorded boundaries (forge-ops-design.yaml h7e):
//! - The runner connects directly (host /var/run/postgresql,
//!   forge_agent) as the process user with the libpq passfile;
//!   Python's proxy switch stays retired, as everywhere else.
//! - Private failed-main admission and lineage binding share the
//!   normal submission transaction. External-profile enqueue must
//!   remain separately qualified before enabling those submissions.
//! - The workflow store is built twice (once for the API's
//!   native-control provider behind a mutex, once for the
//!   coordinator thread): the providers are stateless over the
//!   durable state, the same instance-per-consumer pattern as
//!   the publication composition.

use std::sync::Arc;

use serde_json::Value;

use forge_work::work_api::{ExternalControlPort, WorkApiService};
use forge_work::work_config::WorkApiConfig;
use forge_work::work_error::WorkError;
use forge_work::workflow_policy::CatalogProfile;

use crate::config::PgConfig;
use crate::factory::PgSessionFactory;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use crate::worker_composition::passfile_password;

const RUNNER_DB_HOST: &str = "/var/run/postgresql";
const RUNNER_DB_NAME: &str = "forge_agent";
pub(super) const WORKER_FRESHNESS_SECONDS: f64 = 90.0;
pub(super) const MODE_ORDER: [&str; 3] = ["plan", "review", "implement"];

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

pub(super) fn review_policy(config: &WorkApiConfig) -> ReviewPolicy {
    let policy = &config.repair_policy;
    let text = |key: &str| {
        policy
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let number = |key: &str| policy.get(key).and_then(Value::as_i64).unwrap_or(20);
    ReviewPolicy {
        version: text("version"),
        max_rounds: number("max_rounds"),
        max_stagnant_rounds: number("max_stagnant_rounds"),
        max_infrastructure_retries: number("max_infrastructure_retries"),
        required_hosted_checks: policy
            .get("required_hosted_checks")
            .and_then(Value::as_array)
            .map(|checks| {
                checks
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    }
}

pub(super) fn pg_work_store(
    config: &WorkApiConfig,
    pg: &PgConfig,
) -> Result<PgWorkStore, WorkError> {
    PgWorkStore::new(
        PgSessionFactory::new(pg.clone()),
        config.owner.clone(),
        config.allowed_projects.clone(),
        config.max_pending,
        review_policy(config),
    )
    .with_delivery_enabled(config.delivery_enabled)
    .with_recipe_catalog(config)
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
    if config.owner != pg.owner {
        return Err(WorkError::store("Runner database owner mismatch"));
    }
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
    let catalog_port = PgWorkCatalog {
        pg: pg.clone(),
        owner: config.owner.clone(),
        has_external_profiles: config.profiles.iter().any(|p| p.is_external()),
        delivery_enabled: config.delivery_enabled,
        retry_events: true,
    };
    let service = WorkApiService::new(
        config.clone(),
        Arc::new(pg_work_store(config, pg)?),
        Arc::new(pg_work_store(config, pg)?),
        Arc::new(pg_work_store(config, pg)?),
        Arc::new(catalog_port),
        bridge_catalog(config),
        external_control,
        Some(Arc::new(ChannelNativeControl {
            sender,
            owner: config.owner.clone(),
        })),
        Arc::new(PgPolicyIdentity {
            store: pg_work_store(config, pg)?,
        }),
    )?;
    Ok(RunnerWork {
        service: Arc::new(service),
        workflow_thread: WorkflowThreadStart {
            config: config.clone(),
            pg: pg.clone(),
            receiver,
        },
    })
}

// ---------------------------------------------------------------------
// Usage service (UsageServiceFactory over the Pg store)
// ---------------------------------------------------------------------

pub fn create_usage_service(
    config: &WorkApiConfig,
    pg: &PgConfig,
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
    let pg_config = pg.clone();
    let factory = forge_usage::api::UsageServiceFactory::new(
        Some(usage_config),
        Some(Arc::new(move |config: &forge_usage::store::UsageConfig| {
            let port = crate::usage_store_adapter::PgUsageStore::new(pg_config.clone());
            Arc::new(
                forge_usage::store::UsageStore::new(config.clone(), Arc::new(port), 900, 15)
                    .expect("usage store"),
            ) as Arc<dyn forge_usage::store::UsageReadStore>
        })),
    )?;
    factory.create()
}

mod catalog;
mod control;
mod hooks;

pub(crate) use catalog::branch_row_dto;
use catalog::{bridge_catalog, profile_label};

#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use crate::client::PgSession;
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use crate::work_common::{format_ts, work_err};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use crate::workflow_adapter::PgWorkflowTxFactory;
pub use catalog::{PgPolicyIdentity, PgWorkCatalog};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use control::{handle_control, workflow_thread_main, ControlRequest};
pub use control::{ChannelExternalControl, ChannelNativeControl};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use forge_work::external_workflow::ExternalWorkflowStore;
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use forge_work::work_api::{
    NativeControlPort, PolicyIdentityPort, WorkCatalogPort, WorkResume, WorkReviewDecide,
};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use forge_work::workflow::{ExternalWorkflowHook, RunOnceHook};
pub(crate) use hooks::build_external_store;
pub use hooks::WorkflowThreadStart;
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use hooks::{build_delivery_repair, build_workflow_store, pg_workflow_tx_factory, RepairSubmit};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use serde_json::{json, Map};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use std::collections::{BTreeMap, BTreeSet};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use std::rc::Rc;
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use std::sync::Mutex;
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use tokio_postgres::types::ToSql;
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use uuid::Uuid;

#[cfg(all(test, feature = "test-support"))]
#[path = "../runner_repair_pg_tests.rs"]
mod runner_repair_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "../runner_cicd_pg_tests.rs"]
mod runner_cicd_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "../runner_list_pg_tests.rs"]
mod runner_list_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "../runner_control_replay_pg_tests.rs"]
mod runner_control_replay_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "../runner_result_pg_tests.rs"]
mod runner_result_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "../runner_workflow_transition_pg_tests.rs"]
mod runner_workflow_transition_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "../runner_author_options_pg_tests.rs"]
mod runner_author_options_pg_tests;
