//! The workflow transaction port: the transaction-scoped
//! row-ops surface the coordinator services (workflow.rs and the
//! F4d/F5 recovery services) implement their guard chains over.
//! forge-postgres implements it over PgSession/Tx; rows are the
//! SQL JSON documents (to_jsonb), so timestamps and uuids arrive
//! as strings exactly as the Python dict rows carry them.
//!
//! Closed workflow transitions execute under this exact SQL transaction and its
//! scope-bound authority; public store ports cannot grant workflow authority.

mod busy_check;
mod factory;
mod tx;

pub use busy_check::BusyCheck;
pub use factory::WorkflowTxFactory;
pub use tx::WorkflowTx;
