//! Mechanical `WorkState` queue over migration `0090` + `0091` (`forge_kernel`).

pub mod boot;
pub mod memory;
pub mod port;
pub mod service;
pub mod telemetry;
pub mod types;

#[cfg(test)]
mod tests;

pub use boot::{
    register_service, register_service_with_clock, WorkQueueBootError, WorkQueueConfig,
    WorkQueueServiceFactory, WORK_QUEUE_MEMORY_STORE_GROUP_ID, WORK_QUEUE_SERVICE_BINDING,
    WORK_QUEUE_SERVICE_GROUP_ID, WORK_QUEUE_STORE_BINDING,
};
pub use memory::MemoryWorkQueueStore;
pub use port::{WorkQueueRequest, WorkQueueResponse};
pub use service::WorkQueueService;
pub use telemetry::{
    compute_dora_metrics, compute_toc_telemetry, percentile_cont, DefectEscapeRow,
    DoraMetricsQuery, DoraMetricsView, TelemetryDefectRcaRecord, TocAuthorizationGateDwellRow,
    TocAuthorizationGateSummaryView, TocTelemetryQuery, TocTelemetryView, TocWipAgingRow,
};
pub use types::{
    compute_dynamic_rank, empty_metadata, normalize_touched_files,
    required_stage_facts_for_advance, touched_files_intersect, validate_terminal_closure,
    AdvanceStageInput, BacklogEnqueueInput, BlockKind, ClaimWorkInput,
    ClaimWorkspaceOrderBindingInput, ClaimedWorkItem, EnqueuedWorkItem, ExplicitDependencySpec,
    IntakeKind, OpenBlockDecisionInput, PacketSettleIntakeInput, PacketSliceSpec,
    RecordStageFactInput, ResolveBlockDecisionInput, StageFact, StageFactRecord, TerminalOutcome,
    TerminalSettleInput, TransitionBlockDecision, WorkClaimWorkspaceBinding, WorkDependencyEdge,
    WorkItemKind, WorkItemRecord, WorkQueueError, WorkState, AGING_ROUNDS_PER_STEP,
    DEFAULT_BASE_RANK, DEFAULT_LEASE_TTL_SECS, DEFAULT_REQUIRED_CAPABILITY,
    DRIVE_PACKET_SETTLE_KIND, MAX_BASE_RANK, MAX_LEASE_TTL_SECS, MAX_TOUCHED_FILES, MIN_BASE_RANK,
    MIN_LEASE_TTL_SECS, WORK_BACKLOG_ENQUEUE_KIND,
};
