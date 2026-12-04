//! Reconcile one agent workspace under its durable write lease.

mod coordinator;
mod ledger;
mod port;
mod runtime;

pub use coordinator::WorkspaceSync;
pub use ledger::{Assignment, Repair, RepairLease, Target, WorkspaceLedger};
pub use port::{
    Acquire, Conflict, JobError, JobOutcome, Settlement, SyncAttempt, SyncError, SyncOutcome,
    SyncResult, SyncScope, SyncStoreRequest, SyncStoreResponse,
};

pub use runtime::{Proxy, RepairObservation, RepairStore, Turn};
