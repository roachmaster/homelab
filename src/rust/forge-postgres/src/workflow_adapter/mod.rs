//! The WorkflowTx port over injected transactions (the fused store split
//! of forge-work-v2-design.yaml): row loads render through
//! to_jsonb so rows arrive in the Python dict shape, generic
//! inserts/updates build over a column-type discipline, and the
//! bespoke probes transcribe work_workflow.py's SQL directly.

use crate::tx::Tx;

pub(super) struct WorkflowTxImpl<'x, 't, 'c, 'o> {
    pub(super) tx: &'x mut Tx<'t, 'c>,
    pub(super) owner: &'o str,
    pub(super) allowed_projects: &'o [String],
    pub(super) transition_store: Option<&'o crate::work_store::PgWorkStore>,
    pub(super) scope: u64,
}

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
#[path = "../workflow_adapter_test.rs"]
mod tests;

#[path = "../workflow_transition.rs"]
pub(super) mod transition;

#[cfg(test)]
#[path = "tests/transactions.rs"]
mod transaction_tests;
