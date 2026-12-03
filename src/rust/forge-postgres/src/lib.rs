pub mod boot;
pub mod branch;
pub mod candidate_source;
pub mod ci_event_store;
pub mod client;
pub mod config;
pub mod context_providers;
mod dao;
pub mod delivery_repair_adapter;
pub mod delivery_workers_adapter;
pub mod error;
pub mod external_adapter;
pub mod external_context;
pub mod external_delivery_adapter;
pub mod factory;
pub mod gpu_adapter;
pub mod gpu_worker;
pub mod inference_runs;
pub mod io_client;
pub use io_client::open as open_native_session;
pub mod jenkins_store_adapter;
pub mod jetstream_outbox;
#[cfg(feature = "jetstream")]
pub mod jetstream_worker;
mod manager;
pub mod model_route_proofs;
pub mod peer_validator;
/// This adapter provides a synchronous facade over tokio-postgres, dedicated to PostgreSQL operations.
/// It uses explicit leases, which are values that expire server-side and are not cleaned up by Drop.
/// The transport decision is handled by forge-postgres, and this crate does not route through forge-pg-proxy.
/// The work_* modules implement forge-work's three driven ports (PgWorkStore)
/// over the same session/transaction surface; their helpers stay crate-internal.
#[cfg(any(test, feature = "pg-fixture"))]
pub mod pg_fixture;
pub mod postfix_ledger;
pub mod proxy;
pub mod publication_composition;
pub mod publication_store_adapter;
pub mod reconciler;
pub mod registrar;
pub mod retry_evidence;
pub mod review_store;
pub mod runner_composition;
pub mod task;
pub mod tx;
pub mod usage_store_adapter;
mod util;
pub mod work_admission;
pub mod work_admission_ops;
pub mod work_admission_resume;
pub mod work_admission_submit;
pub mod work_common;
pub mod work_control;
pub mod work_control_policy;
pub mod work_decision;
pub mod work_decision_more;
pub mod work_decision_plan;
pub mod work_decision_review;
mod work_projection;
mod work_projection_cicd;
mod work_projection_queries;
mod work_projection_review;
pub mod work_read;
pub mod work_read_cicd;
pub mod work_read_events;
pub mod work_read_get;
pub mod work_read_list;
pub mod work_read_result;
pub mod work_read_scope;
pub mod work_rows;
pub mod work_store;
pub mod worker;
pub mod worker_adapter;
pub mod worker_adapter_reconciler;
pub mod worker_composition;
pub mod worker_context;
pub mod workflow_adapter;
pub mod workflow_decision;
mod workspace_snapshot;
pub mod workspace_store;

pub use branch::{AgentBranch, AgentBranchUpsert};
pub use config::PgConfig;
pub use dao::DatabaseSession;
pub use dao::DatabaseSession as PgSession;
pub use error::AdapterError;
pub use factory::PgSessionFactory;
pub use reconciler::{ReconcilerApi, RecoveryLease};
pub use tx::Tx;
pub use work_store::{PgWorkStore, ReviewPolicy};
pub use worker::{
    AdvertisedProfile, AdvertisedProject, Claim, PublishReceipt, PublishResult, RenewDeadline,
    RenewStatus, ResultManifest, StopProof, WorkerApi,
};
pub use worker_context::NativeDeliveryContext;

mod work_receipt_replay;

mod work_transition;

#[cfg(test)]
#[path = "lib_sql_redacted_guard_test.rs"]
mod sql_redacted_guard_tests;
