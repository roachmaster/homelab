//! Reconcile one agent workspace under its durable write lease.

mod coordinator;
mod git_checkout;
mod ledger;
mod port;
mod runtime;
mod termination;

pub use termination::pod_stopped;

pub use coordinator::WorkspaceSync;
pub use git_checkout::{CheckoutError, CheckoutReceipt, WorkspaceCheckout};
pub use ledger::{Assignment, Repair, RepairLease, RepairStage, Target, WorkspaceLedger};
pub use port::{
    Acquire, Conflict, JobError, JobOutcome, Settlement, SyncAttempt, SyncError, SyncOutcome,
    SyncResult, SyncScope, SyncStoreRequest, SyncStoreResponse, WorkspaceJobResult,
};

pub use runtime::{Proxy, RepairDisposition, RepairObservation, RepairStop, RepairStore, Turn};
