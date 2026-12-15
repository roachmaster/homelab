//! Forge's PostgreSQL tasks, store implementations, and native client bindings.

pub mod boot;
mod dao;
pub mod io_client;
mod manager;
pub mod task;
mod util;

pub use boot::compatibility::{client, factory, registrar};
#[cfg(feature = "jetstream")]
pub use boot::jetstream_worker;
pub use boot::{config, publication_composition, runner_composition, worker_composition};
pub(crate) use dao::projection::{work_projection, work_projection_cicd, work_projection_review};
pub use dao::{
    branch, branch_guardian, defect_dlq, external_adapter, gpu_worker, jetstream_outbox,
    kernel_branch_publish, kernel_outbox, kernel_store, reconciler, retry_evidence,
    stage1_evidence, stage1_evidence_observer, tx, work_queue, work_read_scope, work_rows, worker,
    worker_context, workflow_adapter,
};
pub(crate) use dao::{work_receipt_replay, work_transition};
pub use io_client::error;
pub use io_client::open as open_native_session;
#[cfg(any(test, feature = "pg-fixture"))]
pub use io_client::pg_fixture;
pub use manager::strategies::context::{
    candidate_source, context_providers, external_context, model_route_proofs, peer_validator,
};
pub use manager::strategies::delivery::{
    delivery_repair_adapter, delivery_workers_adapter, external_delivery_adapter,
    publication_store_adapter,
};
pub use manager::strategies::work::{
    work_admission, work_admission_ops, work_admission_resume, work_admission_submit, work_control,
    work_control_policy, work_decision, work_decision_more, work_decision_plan,
    work_decision_review, work_read, work_read_cicd, work_read_events, work_read_get,
    work_read_list, work_read_result, workspace_store,
};
pub use manager::strategies::worker::{
    review_store, usage_store_adapter, worker_adapter, worker_adapter_reconciler,
};
pub use manager::strategies::{gpu_store as gpu_adapter, postfix_ledger};
pub use manager::work_store;
pub use task::proxy;
pub use util::work_common;
pub(crate) use util::workspace_snapshot;

pub use branch::{AgentBranch, AgentBranchUpsert};
pub use branch_guardian::{BranchAnchorState, PgGuardianStore};
pub use config::PgConfig;
pub use dao::DatabaseSession;
pub use dao::DatabaseSession as PgSession;
pub use defect_dlq::PgDefectDlqStore;
pub use error::AdapterError;
pub use factory::PgSessionFactory;
pub use kernel_branch_publish::{record_branch_published_in_tx, record_branch_published_pg};
pub use kernel_outbox::PgKernelOutbox;
pub use kernel_store::PgKernelStore;
pub use manager::{PgWorkStore, ReviewPolicy};
pub use reconciler::{ReconcilerApi, RecoveryLease};
pub use stage1_evidence::PgStage1EvidenceStore;
pub use stage1_evidence_observer::PgStage1EvidenceObserver;

/// Types accepted and returned by the Stage-1 evidence DAO.
pub mod stage1_append {
    pub use forge_work::kernel::{
        ArtifactBlob, KernelError, Stage1EvidenceAppendInput, Stage1EvidenceReceipt,
        Stage1EvidenceRule,
    };
}
pub use tx::Tx;
pub use work_queue::{PgWorkQueueStore, CLAIM_NEXT_WORK_ITEM_SQL};
pub use worker::{
    AdvertisedProfile, AdvertisedProject, Claim, PublishReceipt, PublishResult, RenewDeadline,
    RenewStatus, ResultManifest, StopProof, WorkerApi,
};
pub use worker_context::NativeDeliveryContext;
