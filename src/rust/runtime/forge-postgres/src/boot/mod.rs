//! Standard `boot` module for `forge-postgres`.
//!
//! Unifies `registrar.rs` and `proxy/store.rs`, provides all upstream store
//! bindings owned by `forge-work`, `forge_work::worker`, `forge_work::publication`,
//! and `forge-usage`, exposes `Factory` impls for every store
//! adapter, wraps proof/candidate filesystem reads behind `ProofFsRequest`
//! `IoClient`, and exports in-memory doubles under `boot::memory`.

mod admin;
mod connection;
mod crud;
mod gpu;
pub mod main_verification;
mod notifications;
mod postfix_ledger;
mod proxy_transport;
mod registration;
mod session;
mod session_registration;
#[cfg(test)]
mod tests;
mod work_store;
mod workflow_transactions;
mod workspace_sync;

#[cfg(any(test, feature = "test-doubles"))]
pub use crate::io_client::{AdminQuery, CrudParameter, CrudQuery};
#[cfg(any(test, feature = "test-doubles"))]
pub use admin::register_admin_with;
pub use admin::{register_admin, AdminConfig, AdminFactory, AdminGrant};
#[cfg(any(test, feature = "test-doubles"))]
pub use crud::register_crud_with;
pub use crud::{register_crud, CrudConfig, CrudFactory, CrudGrant};

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;
#[cfg(any(test, feature = "test-doubles"))]
pub mod rc_consumer_harness;
#[cfg(any(test, feature = "test-doubles"))]
mod rc_db_audit;
#[cfg(any(test, feature = "test-doubles"))]
pub mod rc_db_driver;
#[cfg(any(test, feature = "test-doubles"))]
pub mod rc_kernel_verifier;
#[cfg(any(test, feature = "test-doubles"))]
pub mod rc_memory_broker;
#[cfg(all(any(test, feature = "test-doubles"), feature = "jetstream"))]
pub mod rc_nats_harness;

pub use registration::{
    register, register_with, register_with_facade, BootError, Config, DeliveryStoreFactory,
    Factories, GenericFactories, GpuStoreFactory, InjectedFactory, ProofFsFactory, ProofFsRequest,
    ProofFsResponse, ProxyBootFactory, PublicationStoreFactory, ReviewStoreFactory, SessionFactory,
    SystemProofFs, UsageStoreFactory, WorkStoreFactory, FS_BINDING, GROUP_ID, PROXY_BINDING,
    PUBLICATION_STORE_BINDING, RECONCILER_SESSION_BINDING, USAGE_STORE_BINDING,
    WORKER_SESSION_BINDING, WORKER_STORE_BINDING, WORK_EXTERNAL_BINDING, WORK_STORE_BINDING,
};

pub(crate) use workflow_transactions::native_transactions;

#[cfg(all(test, feature = "test-support"))]
pub(crate) use work_store::pg_work_store;

pub use session::{open_session, DatabaseSessionFactory};

pub(crate) use postfix_ledger::compose_postfix_ledger;

pub(crate) use notifications::wake_provider;

pub use session_registration::{register_reconciler, register_worker};

pub(crate) use proxy_transport::proxy_clients;

pub(crate) use gpu::{compose_gpu_store, gpu_passfile_config};

pub(crate) mod compatibility;
pub mod config;
pub mod delivery_advisory;
#[cfg(feature = "jetstream")]
pub mod jetstream_relay;
#[cfg(feature = "jetstream")]
pub mod jetstream_worker;
pub mod publication_composition;
pub mod runner_composition;
pub mod task_delivery;
pub mod worker_composition;
pub(crate) mod worker_contexts;

pub use crate::dao::stage1_evidence_observer::PgStage1EvidenceObserver;
pub use crate::dao::workspace_jobs::PublishOrders;
pub use crate::dao::workspace_sync::PgWorkspaceStore;
pub use forge_work::worker::workspace_sync::PublishOrderObservation;
pub use workspace_sync::{
    create_workspace_proxy, create_workspace_proxy_with_publish,
    create_workspace_proxy_with_publish_and_verifier, installed_workspace_proxy,
    installed_workspace_proxy_with, installed_workspace_proxy_with_verifier,
    installed_workspace_proxy_with_verifier_transactions, installed_workspace_publish_handoff,
    installed_workspace_publish_handoff_with, register_workspace_store,
    register_workspace_store_with, WorkspaceStoreFactory,
};

mod admitted_session;
mod schema_sessions;

pub use crate::dao::workspace_pod_grants::PgWriterGrants;
mod workspace_grants;
pub use workspace_grants::{register_workspace_supervisor, GrantFactory};

pub mod kernel_store;
pub mod work_queue;
pub use crate::dao::kernel_outbox::PgKernelOutbox;
pub use crate::dao::kernel_store::PgKernelStore;
pub use crate::dao::work_queue::PgWorkQueueStore;
pub use kernel_store::{
    register_kernel_outbox, register_kernel_store, KernelOutboxFactory, KernelStoreFactory,
    KERNEL_OUTBOX_BINDING, KERNEL_OUTBOX_GROUP_ID, KERNEL_STORE_BINDING, KERNEL_STORE_GROUP_ID,
};
pub use work_queue::{register_work_queue_store, WorkQueueStoreFactory, WORK_QUEUE_STORE_GROUP_ID};
