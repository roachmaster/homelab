//! Reconcile one agent workspace under its durable write lease.

mod coordinator;
mod git_checkout;
mod ledger;
mod port;
mod publish_handoff;
mod runtime;
mod termination;
mod verification_input;
mod verification_receipt;
mod writer_fence;
pub use publish_handoff::{
    BundleVerificationCompletion, DisabledPublishOrders, PublishDisposition, PublishHandoffOutcome,
    PublishOrderObservation, PublishStop, PublishStore, WorkspacePublishHandoffTask,
};
pub use verification_input::VerificationBundle;
pub use verification_receipt::{
    DisabledVerificationObserver, FsVerificationReceiptReader, VerificationLookup,
    MAX_VERIFICATION_RECEIPT_BYTES,
};
mod writer_files;
pub use writer_files::{persist_writer_attachment, read_writer_attachment};
mod writer_message;
mod writer_observation;
mod writer_receipt;
mod writer_task;

pub use termination::{pod_stopped, writer_oom_stopped};
pub use writer_fence::{WriterFence, WriterIdentity, WriterRole};
pub use writer_message::WriterMessage;
pub use writer_receipt::write_termination;
pub use writer_task::{
    FilePublishReceiptAuthority, PublishAuthorityQuery, PublishGrant, VerifiedPublishReceipt,
    WorkspaceJobOrder, WorkspaceWriterTask, MAX_PROJECTED_BYTES,
};

pub use coordinator::WorkspaceSync;
pub use git_checkout::{
    canonical_agent_feature_ref, CheckoutError, CheckoutReceipt, WorkspaceCheckout,
};
pub use ledger::{
    Assignment, PublishLease, Repair, RepairLease, RepairStage, Target, WorkspaceLedger,
};
pub use port::{
    Acquire, Conflict, JobError, JobOutcome, Settlement, SyncAttempt, SyncError, SyncOutcome,
    SyncResult, SyncScope, SyncStoreRequest, SyncStoreResponse, WorkspaceJobResult,
};

pub use runtime::{Proxy, RepairDisposition, RepairObservation, RepairStop, RepairStore, Turn};

mod pod_grant;
pub use pod_grant::{
    GrantClusterRequest, GrantClusterResult, GrantStoreRequest, GrantStoreResult, GrantTurn,
    PendingWriter, WorkspaceGrantTask, WriterIntent,
};
