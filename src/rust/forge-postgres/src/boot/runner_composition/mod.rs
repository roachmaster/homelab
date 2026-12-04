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

mod entrypoints;
pub use entrypoints::{create_usage_service, create_work_service, runner_pg_config, RunnerWork};

mod control;
#[cfg(all(test, feature = "test-support"))]
use {
    crate::config::PgConfig, forge_work::work_api::WorkApiService,
    forge_work::work_config::WorkApiConfig, forge_work::work_error::WorkError, std::sync::Arc,
};

mod hooks;

pub(crate) use crate::manager::branch_row_dto;

#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use crate::client::PgSession;
pub use crate::manager::{PgPolicyIdentity, PgWorkCatalog};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use crate::work_common::{format_ts, work_err};
#[cfg(all(test, feature = "test-support"))]
#[allow(unused_imports)]
use crate::workflow_adapter::PgWorkflowTxFactory;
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
use serde_json::{json, Map, Value};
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
#[path = "tests/runner_repair.rs"]
mod runner_repair_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "tests/runner_cicd.rs"]
mod runner_cicd_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "tests/runner_list.rs"]
mod runner_list_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "tests/runner_control_replay.rs"]
mod runner_control_replay_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "tests/runner_result.rs"]
mod runner_result_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "tests/runner_workflow_transition.rs"]
mod runner_workflow_transition_pg_tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "tests/runner_author_options.rs"]
mod runner_author_options_pg_tests;
