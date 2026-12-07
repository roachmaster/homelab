//! The WorkflowTx port over injected transactions (the fused store split
//! of forge-work-v2-design.yaml): row loads render through
//! to_jsonb so rows arrive in the Python dict shape, generic
//! inserts/updates build over a column-type discipline, and the
//! bespoke probes transcribe work_workflow.py's SQL directly.

mod handle;

mod dispatch_feedback;
mod factory;
mod retry_events;
mod sql_binding;
mod tx_core;
mod tx_dispatch;
mod tx_feedback_followup;
mod tx_mutations;
mod tx_plan_lineage;
mod tx_retry_receipts;

pub use factory::PgWorkflowTxFactory;

#[cfg(test)]
#[allow(unused_imports)]
use serde_json::Value;
#[cfg(test)]
#[allow(unused_imports)]
use sql_binding::{bind, col_type, is_int4_column, placeholder, uuid_of, Params, Ty};
#[cfg(test)]
#[allow(unused_imports)]
use uuid::Uuid;

#[cfg(test)]
#[path = "tests/bindings.rs"]
mod tests;

mod transition;

#[cfg(test)]
#[path = "tests/transactions.rs"]
mod transaction_tests;

#[cfg(test)]
#[path = "tests/workflow_tx_core_offline.rs"]
mod offline_core_tests;

#[cfg(test)]
#[path = "tests/workflow_tx_lineage_offline.rs"]
mod offline_lineage_tests;
