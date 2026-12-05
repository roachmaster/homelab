//! Reconcile one agent workspace under its durable write lease.

mod coordinator;
mod git_checkout;
mod ledger;
mod port;
mod runtime;
mod termination;
mod writer_message;
mod writer_receipt;
mod writer_task;

pub use termination::pod_stopped;
pub use writer_message::WriterMessage;
pub use writer_receipt::write_termination;
pub use writer_task::{WorkspaceJobOrder, WorkspaceWriterTask};

pub use coordinator::WorkspaceSync;
pub use git_checkout::{CheckoutError, CheckoutReceipt, WorkspaceCheckout};
pub use ledger::{Assignment, Repair, RepairLease, RepairStage, Target, WorkspaceLedger};
pub use port::{
    Acquire, Conflict, JobError, JobOutcome, Settlement, SyncAttempt, SyncError, SyncOutcome,
    SyncResult, SyncScope, SyncStoreRequest, SyncStoreResponse, WorkspaceJobResult,
};

pub use runtime::{Proxy, RepairDisposition, RepairObservation, RepairStop, RepairStore, Turn};
