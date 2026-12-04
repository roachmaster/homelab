//! Converts CRUD strategy plans into bound PostgreSQL requests.

mod admin;
mod admin_statements;
pub(crate) mod catalog;
pub(crate) mod ci_event_transaction;
pub(crate) mod ci_events;
pub(crate) mod ci_observations;
mod exact_delete;
mod execute;
pub mod gpu_worker;
mod postfix_ledger;
mod repair_receipt;
mod session;
#[cfg(test)]
mod tests;
mod workflow_transactions;

pub(crate) use admin::{execute_admin, AdminDao};
pub(crate) use admin_statements::AdminStatements;
pub(crate) use execute::CrudDao;

pub(crate) use workflow_transactions::WorkflowTransactions;

pub(crate) use repair_receipt::RepairReceiptDao;

pub use session::DatabaseSession;

pub(crate) use postfix_ledger::PostfixLedgerDao;

pub use gpu_worker::GpuWorkerApi;

pub mod branch;
pub mod external_adapter;
pub mod jetstream_outbox;
pub(crate) mod projection;
pub mod reconciler;
pub mod retry_evidence;
pub mod tx;
pub(crate) mod work_receipt_replay;
pub mod work_rows;
pub(crate) mod work_sessions;
pub(crate) mod work_transition;
pub mod worker;
pub mod workflow_adapter;

pub mod worker_context;

pub mod work_read_scope;
