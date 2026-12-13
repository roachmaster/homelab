//! Driven `IoClient` port contract for `MemoryWorkQueueStore` and `PgWorkQueueStore`.

use super::telemetry::{DoraMetricsQuery, DoraMetricsView, TocTelemetryQuery, TocTelemetryView};
use super::types::{
    AdvanceStageInput, BacklogEnqueueInput, ClaimWorkInput, ClaimedWorkItem, EnqueuedWorkItem,
    OpenBlockDecisionInput, PacketSettleIntakeInput, RecordStageFactInput,
    ResolveBlockDecisionInput, StageFactRecord, TerminalSettleInput, TransitionBlockDecision,
    WorkClaimWorkspaceBinding, WorkDependencyEdge, WorkItemRecord,
};
use uuid::Uuid;

/// Narrow typed persistence requests executed by `MemoryWorkQueueStore` and `PgWorkQueueStore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkQueueRequest {
    /// Admit one `work.backlog.enqueue@1` item into `queued`, stamping `enqueued_at_claim_seq`
    /// and inserting `'merged'`-fact dependency edges for any `touched_files` overlap.
    EnqueueBacklog(BacklogEnqueueInput),
    /// Unpack one `drive.packet.settle@1` settlement into `queued` items in declared slice order,
    /// stamping `enqueued_at_claim_seq` and inserting `'merged'`-fact overlap edges.
    IntakeSettledPacket(PacketSettleIntakeInput),
    /// Claim the highest-priority (lowest `dynamic_rank`) claimable `queued` item for a principal
    /// whose active grants cover `required_capability`, using `FOR UPDATE SKIP LOCKED`.
    ClaimNext(ClaimWorkInput),
    /// Append one immutable stage fact row (`ON CONFLICT DO NOTHING` idempotency).
    RecordStageFact(RecordStageFactInput),
    /// Advance a work item to its next forward `WorkState` after verifying required stage facts
    /// and zero open `transition_block_decisions`.
    AdvanceStage(AdvanceStageInput),
    /// Atomically close a work item (`work_state = 'done'`, `terminal_outcome`, `settled_at`).
    SettleTerminal(TerminalSettleInput),
    /// Open a `TransitionBlockDecision` (`resolved_at IS NULL`) without altering `work_state`.
    OpenBlockDecision(OpenBlockDecisionInput),
    /// Resolve an open `TransitionBlockDecision` (`resolved_at = now`).
    ResolveBlockDecision(ResolveBlockDecisionInput),
    /// Load a single work item by ID within RLS scope.
    GetWorkItem { work_item_id: Uuid },
    /// List dependency edges owned by `work_item_id`.
    ListDependencies { work_item_id: Uuid },
    /// List currently open (`resolved_at IS NULL`) block decisions for `work_item_id`.
    ListOpenBlocks { work_item_id: Uuid },
    /// Read the current monotonic `claim_seq` for `project_alias` (0 if uninitialized).
    CurrentClaimSeq { project_alias: String },
    /// Look up one immutable claim -> workspace-order binding by `claim_id` (migration `0094`).
    GetClaimWorkspaceBinding { claim_id: Uuid },
    /// Look up one immutable claim -> workspace-order binding by `workspace_order_lease`.
    FindClaimBindingByWorkspaceOrder { workspace_order_lease: Uuid },
    /// Look up one immutable claim -> workspace-order binding by `writer_job_uid`.
    FindClaimBindingByWriterJobUid { writer_job_uid: Uuid },
    /// List immutable claim -> workspace-order bindings recorded for `work_item_id` (newest first).
    ListClaimWorkspaceBindings { work_item_id: Uuid },
    /// Read DORA-5 metrics from the `0090` telemetry view (`forge_kernel.dora_metrics_v`).
    ReadDoraMetrics(DoraMetricsQuery),
    /// Read TOC WIP aging, authorization-gate dwell intervals, and defect escape clusters
    /// from the `0090` telemetry views.
    ReadTocTelemetry(TocTelemetryQuery),
}

/// Typed responses returned by `WorkQueueRequest`.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkQueueResponse {
    Enqueued(EnqueuedWorkItem),
    PacketEnqueued(Vec<EnqueuedWorkItem>),
    Claimed(Option<ClaimedWorkItem>),
    StageFactRecorded {
        fact: StageFactRecord,
        already_recorded: bool,
    },
    Advanced(WorkItemRecord),
    Settled(WorkItemRecord),
    BlockOpened(TransitionBlockDecision),
    BlockResolved(TransitionBlockDecision),
    WorkItem(Option<WorkItemRecord>),
    Dependencies(Vec<WorkDependencyEdge>),
    OpenBlocks(Vec<TransitionBlockDecision>),
    ClaimSeq(i64),
    ClaimWorkspaceBinding(Option<WorkClaimWorkspaceBinding>),
    ClaimWorkspaceBindings(Vec<WorkClaimWorkspaceBinding>),
    DoraMetrics(DoraMetricsView),
    TocTelemetry(TocTelemetryView),
}
