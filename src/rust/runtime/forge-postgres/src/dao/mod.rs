//! Binds scoped Forge operations to PostgreSQL statements.

mod admin;
mod admin_statements;
pub(crate) mod catalog;
mod exact_delete;
mod execute;
pub mod gpu_worker;
mod postfix_ledger;
mod repair_receipt;
mod session;
pub(crate) mod strategies;
#[cfg(test)]
mod tests;
mod workflow_transactions;
pub(crate) mod workspace_jobs;
pub(crate) mod workspace_sync;

pub(crate) use admin::{execute_admin, AdminDao};
pub(crate) use admin_statements::AdminStatements;
pub(crate) use execute::CrudDao;

pub(crate) use workflow_transactions::WorkflowTransactions;

pub(crate) use repair_receipt::RepairReceiptDao;

pub use session::DatabaseSession;
pub use strategies::{external_adapter, workflow_adapter};
pub(crate) use strategies::{work_repair, work_submission};

pub(crate) use postfix_ledger::PostfixLedgerDao;

pub use gpu_worker::GpuWorkerApi;

pub mod branch;
pub mod branch_guardian;
pub mod defect_dlq;
pub mod jetstream_outbox;
pub mod kernel_branch_publish;
pub(crate) mod kernel_dual_write;
#[cfg(test)]
mod kernel_dual_write_confirm_tests;
pub(crate) mod kernel_dual_write_review;
#[cfg(test)]
mod kernel_dual_write_round2_tests;
#[cfg(test)]
mod kernel_dual_write_round3_double;
#[cfg(test)]
mod kernel_dual_write_round3_tests;
#[cfg(test)]
mod kernel_dual_write_tests;
pub(crate) mod kernel_dual_write_worker;
pub mod kernel_outbox;
#[cfg(test)]
mod kernel_slice2_regression_tests;
pub mod kernel_store;
mod kernel_store_mirror;
pub(crate) mod kernel_store_rows;
#[cfg(test)]
mod kernel_store_tests;
pub(crate) mod projection;
pub mod reconciler;
pub mod retry_evidence;
pub mod stage1_evidence;
pub mod stage1_evidence_observer;
#[cfg(test)]
mod stage1_evidence_observer_tests;
#[cfg(test)]
mod stage1_evidence_test_double;
#[cfg(test)]
mod stage1_evidence_tests;
pub mod tx;
pub(crate) mod work_receipt_replay;
pub mod work_rows;
pub(crate) mod work_sessions;
pub(crate) mod work_transition;
pub mod worker;

pub mod worker_context;

pub mod work_queue;
mod work_queue_rows;
#[cfg(test)]
mod work_queue_telemetry_tests;
#[cfg(test)]
mod work_queue_tests;
pub mod work_read_scope;

pub(crate) mod schema_admission;
pub(crate) mod workspace_pod_grants;
