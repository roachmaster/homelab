//! Pure FSM Event-Store Kernel (`orchestrations`, `sub_events`, `artifacts`, `outbox`).

pub mod fsm;
pub mod memory;
pub mod port;
pub mod types;

#[cfg(test)]
mod tests;

pub use fsm::{
    evaluate_start, evaluate_transition, StartOrchestrationCommand, TransitionAction,
    TransitionCommand,
};
pub use memory::MemoryKernelStore;
pub use port::{ClaimSpec, CommittedEvent, KernelStoreRequest, KernelStoreResponse};
pub use types::{
    ArtifactBlob, KernelError, LifecycleKind, NodeRole, OrchestrationHead, OrchestrationStatus,
    OutboxRecord, OutboxWakeup, SubEventPayload, SubEventRecord, UsageMetrics, VisibilityBoundary,
    MAX_ARTIFACT_BYTES, MAX_OVERVIEW_BYTES, MAX_PAYLOAD_BYTES,
};
