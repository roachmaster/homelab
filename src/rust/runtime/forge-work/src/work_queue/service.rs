//! Capability service for the mechanical `WorkState` queue (`work.backlog.enqueue@1`,
//! `drive.packet.settle@1`, agent-agnostic claiming, stage advancement, terminal closure,
//! and authorization-gate block decisions).

use super::port::{WorkQueueRequest, WorkQueueResponse};
use super::telemetry::{DoraMetricsQuery, DoraMetricsView, TocTelemetryQuery, TocTelemetryView};
use super::types::{
    empty_metadata, validate_owner_id, validate_project_alias, AdvanceStageInput,
    BacklogEnqueueInput, BlockKind, ClaimWorkInput, ClaimWorkspaceOrderBindingInput,
    ClaimedWorkItem, EnqueuedWorkItem, OpenBlockDecisionInput, PacketSettleIntakeInput,
    PacketSliceSpec, RecordStageFactInput, ResolveBlockDecisionInput, StageFact, StageFactRecord,
    TerminalOutcome, TerminalSettleInput, TransitionBlockDecision, WorkClaimWorkspaceBinding,
    WorkDependencyEdge, WorkItemRecord, WorkQueueError, WorkState, DEFAULT_LEASE_TTL_SECS,
};
use crate::drive_packet::DrivePacketSettled;
use crate::event_delivery::WorkspacePvcReady;
use crate::kernel::VisibilityBoundary;
use forge_core::io_client::IoClient;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub type ClockMsFn = Arc<dyn Fn() -> i64 + Send + Sync>;

fn system_clock_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Mechanical `WorkState` queue service operating strictly behind a `WorkQueueRequest` `IoClient`.
#[derive(Clone)]
pub struct WorkQueueService<S> {
    owner_id: String,
    allowed_projects: BTreeSet<String>,
    store: S,
    clock_ms: ClockMsFn,
}

impl<S> WorkQueueService<S> {
    pub fn new(
        owner_id: impl Into<String>,
        allowed_projects: BTreeSet<String>,
        store: S,
    ) -> Result<Self, WorkQueueError> {
        Self::with_clock(owner_id, allowed_projects, store, Arc::new(system_clock_ms))
    }

    pub fn with_clock(
        owner_id: impl Into<String>,
        allowed_projects: BTreeSet<String>,
        store: S,
        clock_ms: ClockMsFn,
    ) -> Result<Self, WorkQueueError> {
        let owner_id = owner_id.into();
        validate_owner_id(&owner_id)?;
        if allowed_projects.is_empty() {
            return Err(WorkQueueError::Validation(
                "allowed_projects must contain at least one project_alias".into(),
            ));
        }
        for project in &allowed_projects {
            validate_project_alias(project)?;
        }
        Ok(Self {
            owner_id,
            allowed_projects,
            store,
            clock_ms,
        })
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub fn allowed_projects(&self) -> &BTreeSet<String> {
        &self.allowed_projects
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    fn ensure_project_allowed(&self, project_alias: &str) -> Result<(), WorkQueueError> {
        if !self.allowed_projects.contains(project_alias) {
            return Err(WorkQueueError::Unauthorized(format!(
                "project `{project_alias}` is not allowed for this WorkQueueService"
            )));
        }
        Ok(())
    }
}

impl<S> WorkQueueService<S>
where
    S: IoClient<Request = WorkQueueRequest, Response = WorkQueueResponse, Error = WorkQueueError>,
{
    /// Admit a `work.backlog.enqueue@1` item into `'queued'`.
    pub fn enqueue_backlog(
        &self,
        mut input: BacklogEnqueueInput,
    ) -> Result<EnqueuedWorkItem, WorkQueueError> {
        self.ensure_project_allowed(&input.project_alias)?;
        if input.now_unix_ms == 0 {
            input.now_unix_ms = (self.clock_ms)();
        }
        let input = input.normalize_and_validate()?;
        match self
            .store
            .execute(WorkQueueRequest::EnqueueBacklog(input))?
        {
            WorkQueueResponse::Enqueued(item) => Ok(item),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for EnqueueBacklog".into(),
            )),
        }
    }

    /// Admit unpacked slices from a `drive.packet.settle@1` settlement into `'queued'`.
    pub fn intake_settled_packet(
        &self,
        mut input: PacketSettleIntakeInput,
    ) -> Result<Vec<EnqueuedWorkItem>, WorkQueueError> {
        self.ensure_project_allowed(&input.project_alias)?;
        if input.now_unix_ms == 0 {
            input.now_unix_ms = (self.clock_ms)();
        }
        let input = input.normalize_and_validate()?;
        match self
            .store
            .execute(WorkQueueRequest::IntakeSettledPacket(input))?
        {
            WorkQueueResponse::PacketEnqueued(items) => Ok(items),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for IntakeSettledPacket".into(),
            )),
        }
    }

    /// Bridge a succeeded `DrivePacketSettled` receipt directly into `drive.packet.settle@1`
    /// queue intake. Rejects failed settlements before touching the store.
    pub fn intake_from_drive_packet_settled(
        &self,
        settled: &DrivePacketSettled,
        visibility_boundary: VisibilityBoundary,
        policy_digest: Option<String>,
        slices: Vec<PacketSliceSpec>,
    ) -> Result<Vec<EnqueuedWorkItem>, WorkQueueError> {
        if settled.status != "succeeded" {
            return Err(WorkQueueError::Validation(format!(
                "cannot enqueue slices from non-succeeded drive.packet.settle status `{}`",
                settled.status
            )));
        }
        self.intake_settled_packet(PacketSettleIntakeInput {
            project_alias: settled.project_alias.clone(),
            visibility_boundary,
            correlation_id: Some(settled.correlation_id),
            policy_digest,
            slices,
            now_unix_ms: (self.clock_ms)(),
        })
    }

    /// Claim the highest-priority (lowest `dynamic_rank`) claimable item for `principal_id`.
    pub fn claim_next(
        &self,
        project_alias: impl Into<String>,
        principal_id: impl Into<String>,
        lease_token: Uuid,
        lease_ttl_secs: Option<u64>,
    ) -> Result<Option<ClaimedWorkItem>, WorkQueueError> {
        self.claim_next_internal(
            project_alias,
            principal_id,
            lease_token,
            lease_ttl_secs,
            None,
        )
    }

    /// Atomically claim the correlated item and reserve its workspace order.
    /// Existing completed bindings may also be imported through this entry point.
    pub fn claim_next_with_workspace_binding(
        &self,
        project_alias: impl Into<String>,
        principal_id: impl Into<String>,
        lease_token: Uuid,
        lease_ttl_secs: Option<u64>,
        workspace_binding: ClaimWorkspaceOrderBindingInput,
    ) -> Result<Option<ClaimedWorkItem>, WorkQueueError> {
        self.claim_next_internal(
            project_alias,
            principal_id,
            lease_token,
            lease_ttl_secs,
            Some(workspace_binding),
        )
    }

    fn claim_next_internal(
        &self,
        project_alias: impl Into<String>,
        principal_id: impl Into<String>,
        lease_token: Uuid,
        lease_ttl_secs: Option<u64>,
        workspace_binding: Option<ClaimWorkspaceOrderBindingInput>,
    ) -> Result<Option<ClaimedWorkItem>, WorkQueueError> {
        let project_alias = project_alias.into();
        self.ensure_project_allowed(&project_alias)?;
        let input = ClaimWorkInput {
            project_alias,
            principal_id: principal_id.into(),
            lease_token,
            lease_ttl_secs: lease_ttl_secs.unwrap_or(DEFAULT_LEASE_TTL_SECS),
            now_unix_ms: (self.clock_ms)(),
            workspace_binding,
        };
        input.validate()?;
        match self.store.execute(WorkQueueRequest::ClaimNext(input))? {
            WorkQueueResponse::Claimed(claimed) => Ok(claimed),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for ClaimNext".into(),
            )),
        }
    }

    /// Append one immutable stage fact (`merged`, `main_embedded_passed`, `rc_passed`,
    /// `deployed`, `qa_passed`).
    pub fn record_stage_fact(
        &self,
        mut input: RecordStageFactInput,
    ) -> Result<(StageFactRecord, bool), WorkQueueError> {
        self.ensure_project_allowed(&input.project_alias)?;
        if input.now_unix_ms == 0 {
            input.now_unix_ms = (self.clock_ms)();
        }
        input.validate()?;
        match self
            .store
            .execute(WorkQueueRequest::RecordStageFact(input))?
        {
            WorkQueueResponse::StageFactRecorded {
                fact,
                already_recorded,
            } => Ok((fact, already_recorded)),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for RecordStageFact".into(),
            )),
        }
    }

    /// Advance a work item to the next pipeline stage after verifying its required stage fact(s).
    pub fn advance_stage(
        &self,
        mut input: AdvanceStageInput,
    ) -> Result<WorkItemRecord, WorkQueueError> {
        if input.now_unix_ms == 0 {
            input.now_unix_ms = (self.clock_ms)();
        }
        input.validate()?;
        match self.store.execute(WorkQueueRequest::AdvanceStage(input))? {
            WorkQueueResponse::Advanced(item) => Ok(item),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for AdvanceStage".into(),
            )),
        }
    }

    /// Advance a completed workspace claim using the verified publication candidate.
    pub fn advance_workspace_claim(
        &self,
        workspace_order_lease: Uuid,
        candidate_commit_oid: String,
        candidate_tree_sha: String,
    ) -> Result<WorkItemRecord, WorkQueueError> {
        let binding = self
            .find_claim_binding_by_workspace_order(workspace_order_lease)?
            .ok_or_else(|| {
                WorkQueueError::NotFound(format!(
                    "completed workspace claim for lease `{workspace_order_lease}`"
                ))
            })?;
        self.ensure_project_allowed(&binding.project_alias)?;
        let item = self.get_work_item(binding.work_item_id)?.ok_or_else(|| {
            WorkQueueError::NotFound(format!("work item `{}`", binding.work_item_id))
        })?;
        if item.work_state == WorkState::Stage1Verify
            && item.candidate_commit_oid.as_ref() == Some(&candidate_commit_oid)
            && item.candidate_tree_sha.as_ref() == Some(&candidate_tree_sha)
        {
            return Ok(item);
        }
        if item.lease_token != Some(binding.claim_id) {
            return Err(WorkQueueError::Conflict(format!(
                "workspace claim `{}` is no longer current",
                binding.claim_id
            )));
        }
        self.advance_stage(AdvanceStageInput {
            work_item_id: item.work_item_id,
            expected_version: item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(candidate_tree_sha),
            candidate_commit_oid: Some(candidate_commit_oid),
            now_unix_ms: 0,
        })
    }

    /// Atomically move a work item to `done` with `terminal_outcome` + `settled_at`.
    pub fn settle_terminal(
        &self,
        work_item_id: Uuid,
        expected_version: i64,
        outcome: TerminalOutcome,
    ) -> Result<WorkItemRecord, WorkQueueError> {
        let input = TerminalSettleInput {
            work_item_id,
            expected_version,
            outcome,
            now_unix_ms: (self.clock_ms)(),
        };
        input.validate()?;
        match self
            .store
            .execute(WorkQueueRequest::SettleTerminal(input))?
        {
            WorkQueueResponse::Settled(item) => Ok(item),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for SettleTerminal".into(),
            )),
        }
    }

    /// Open a persisted `authorization_gate` `TransitionBlockDecision` (`resolved_at = None`)
    /// without altering the work item's `work_state`.
    #[allow(clippy::too_many_arguments)]
    pub fn open_authorization_gate(
        &self,
        work_item_id: Uuid,
        transition: impl Into<String>,
        to_state: Option<WorkState>,
        rule_id: impl Into<String>,
        policy_version: impl Into<String>,
        evidence_ref: Option<String>,
        resolution: Option<String>,
    ) -> Result<TransitionBlockDecision, WorkQueueError> {
        let input = OpenBlockDecisionInput {
            decision_id: None,
            work_item_id,
            correlation_id: None,
            transition: transition.into(),
            to_state,
            block_kind: BlockKind::AuthorizationGate,
            rule_id: rule_id.into(),
            policy_version: policy_version.into(),
            evidence_ref,
            resolution,
            metadata: empty_metadata(),
            now_unix_ms: (self.clock_ms)(),
        };
        input.validate()?;
        match self
            .store
            .execute(WorkQueueRequest::OpenBlockDecision(input))?
        {
            WorkQueueResponse::BlockOpened(decision) => Ok(decision),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for OpenBlockDecision".into(),
            )),
        }
    }

    /// Open any typed `TransitionBlockDecision` (`unmet_dependency`, `stage_failure`,
    /// `authorization_gate`) without changing `work_state`.
    pub fn open_block_decision(
        &self,
        mut input: OpenBlockDecisionInput,
    ) -> Result<TransitionBlockDecision, WorkQueueError> {
        if input.now_unix_ms == 0 {
            input.now_unix_ms = (self.clock_ms)();
        }
        input.validate()?;
        match self
            .store
            .execute(WorkQueueRequest::OpenBlockDecision(input))?
        {
            WorkQueueResponse::BlockOpened(decision) => Ok(decision),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for OpenBlockDecision".into(),
            )),
        }
    }

    /// Resolve an open `TransitionBlockDecision`.
    pub fn resolve_block_decision(
        &self,
        decision_id: Uuid,
        resolved_by: impl Into<String>,
        resolution: Option<String>,
    ) -> Result<TransitionBlockDecision, WorkQueueError> {
        let input = ResolveBlockDecisionInput {
            decision_id,
            resolved_by: resolved_by.into(),
            resolution,
            now_unix_ms: (self.clock_ms)(),
        };
        input.validate()?;
        match self
            .store
            .execute(WorkQueueRequest::ResolveBlockDecision(input))?
        {
            WorkQueueResponse::BlockResolved(decision) => Ok(decision),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for ResolveBlockDecision".into(),
            )),
        }
    }

    pub fn get_work_item(
        &self,
        work_item_id: Uuid,
    ) -> Result<Option<WorkItemRecord>, WorkQueueError> {
        match self
            .store
            .execute(WorkQueueRequest::GetWorkItem { work_item_id })?
        {
            WorkQueueResponse::WorkItem(item) => Ok(item),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for GetWorkItem".into(),
            )),
        }
    }

    pub fn list_dependencies(
        &self,
        work_item_id: Uuid,
    ) -> Result<Vec<WorkDependencyEdge>, WorkQueueError> {
        match self
            .store
            .execute(WorkQueueRequest::ListDependencies { work_item_id })?
        {
            WorkQueueResponse::Dependencies(edges) => Ok(edges),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for ListDependencies".into(),
            )),
        }
    }

    pub fn list_open_blocks(
        &self,
        work_item_id: Uuid,
    ) -> Result<Vec<TransitionBlockDecision>, WorkQueueError> {
        match self
            .store
            .execute(WorkQueueRequest::ListOpenBlocks { work_item_id })?
        {
            WorkQueueResponse::OpenBlocks(blocks) => Ok(blocks),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for ListOpenBlocks".into(),
            )),
        }
    }

    pub fn current_claim_seq(
        &self,
        project_alias: impl Into<String>,
    ) -> Result<i64, WorkQueueError> {
        let project_alias = project_alias.into();
        self.ensure_project_allowed(&project_alias)?;
        match self
            .store
            .execute(WorkQueueRequest::CurrentClaimSeq { project_alias })?
        {
            WorkQueueResponse::ClaimSeq(seq) => Ok(seq),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for CurrentClaimSeq".into(),
            )),
        }
    }

    pub fn get_claim_workspace_binding(
        &self,
        claim_id: Uuid,
    ) -> Result<Option<WorkClaimWorkspaceBinding>, WorkQueueError> {
        match self
            .store
            .execute(WorkQueueRequest::GetClaimWorkspaceBinding { claim_id })?
        {
            WorkQueueResponse::ClaimWorkspaceBinding(binding) => Ok(binding),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for GetClaimWorkspaceBinding".into(),
            )),
        }
    }

    pub fn find_claim_binding_by_workspace_order(
        &self,
        workspace_order_lease: Uuid,
    ) -> Result<Option<WorkClaimWorkspaceBinding>, WorkQueueError> {
        match self
            .store
            .execute(WorkQueueRequest::FindClaimBindingByWorkspaceOrder {
                workspace_order_lease,
            })? {
            WorkQueueResponse::ClaimWorkspaceBinding(binding) => Ok(binding),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for FindClaimBindingByWorkspaceOrder".into(),
            )),
        }
    }

    /// Verify that the supervisor has completed the exact lease announced by
    /// the proxy. The broker notification carries no authority to bind a Job.
    pub fn workspace_pvc_claim_completed(
        &self,
        ready: &WorkspacePvcReady,
    ) -> Result<bool, WorkQueueError> {
        ready
            .validate()
            .map_err(|error| WorkQueueError::Validation(error.to_string()))?;
        self.ensure_project_allowed(&ready.project)?;
        if ready.owner != self.owner_id {
            return Err(WorkQueueError::Unauthorized(
                "PVC-ready owner mismatch".into(),
            ));
        }
        let Some(binding) = self.find_claim_binding_by_workspace_order(ready.lease)? else {
            return Ok(false);
        };
        if binding.owner_id != ready.owner
            || binding.project_alias != ready.project
            || binding.visibility_boundary != VisibilityBoundary::Internal
            || binding.workspace_order_lease != ready.lease
            || !matches!(binding.claimed_by.as_str(), "forge_coding_worker")
                && binding.claimed_by != format!("forge_coding_worker:{}", ready.agent)
        {
            return Err(WorkQueueError::Unauthorized(
                "PVC-ready binding mismatch".into(),
            ));
        }
        Ok(binding.writer_job_uid.is_some_and(|job| !job.is_nil()))
    }

    pub fn find_claim_binding_by_writer_job_uid(
        &self,
        writer_job_uid: Uuid,
    ) -> Result<Option<WorkClaimWorkspaceBinding>, WorkQueueError> {
        match self
            .store
            .execute(WorkQueueRequest::FindClaimBindingByWriterJobUid { writer_job_uid })?
        {
            WorkQueueResponse::ClaimWorkspaceBinding(binding) => Ok(binding),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for FindClaimBindingByWriterJobUid".into(),
            )),
        }
    }

    pub fn list_claim_workspace_bindings(
        &self,
        work_item_id: Uuid,
    ) -> Result<Vec<WorkClaimWorkspaceBinding>, WorkQueueError> {
        match self
            .store
            .execute(WorkQueueRequest::ListClaimWorkspaceBindings { work_item_id })?
        {
            WorkQueueResponse::ClaimWorkspaceBindings(rows) => Ok(rows),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for ListClaimWorkspaceBindings".into(),
            )),
        }
    }

    /// Read DORA-5 delivery metrics for `project_alias` from the `0090` telemetry surface.
    pub fn read_dora_metrics(
        &self,
        project_alias: impl Into<String>,
    ) -> Result<DoraMetricsView, WorkQueueError> {
        let query = DoraMetricsQuery::new(project_alias);
        query.validate()?;
        self.ensure_project_allowed(&query.project_alias)?;
        match self
            .store
            .execute(WorkQueueRequest::ReadDoraMetrics(query))?
        {
            WorkQueueResponse::DoraMetrics(view) => Ok(view),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for ReadDoraMetrics".into(),
            )),
        }
    }

    /// Read TOC WIP aging, authorization-gate wait dwell intervals, and defect escape clusters.
    pub fn read_toc_telemetry(
        &self,
        project_alias: impl Into<String>,
        include_resolved_gates: bool,
    ) -> Result<TocTelemetryView, WorkQueueError> {
        let query =
            TocTelemetryQuery::new(project_alias, include_resolved_gates, (self.clock_ms)());
        query.validate()?;
        self.ensure_project_allowed(&query.project_alias)?;
        match self
            .store
            .execute(WorkQueueRequest::ReadTocTelemetry(query))?
        {
            WorkQueueResponse::TocTelemetry(view) => Ok(view),
            _ => Err(WorkQueueError::Store(
                "unexpected store response for ReadTocTelemetry".into(),
            )),
        }
    }

    /// Convenience helper confirming `stage_fact` was recorded for a candidate tree.
    #[allow(clippy::too_many_arguments)]
    pub fn record_stage_fact_simple(
        &self,
        project_alias: impl Into<String>,
        candidate_tree_sha: impl Into<String>,
        work_item_id: Option<Uuid>,
        stage_fact: StageFact,
        actor_id: impl Into<String>,
        evidence_ref: impl Into<String>,
    ) -> Result<(StageFactRecord, bool), WorkQueueError> {
        self.record_stage_fact(RecordStageFactInput {
            project_alias: project_alias.into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: candidate_tree_sha.into(),
            candidate_commit_oid: None,
            work_item_id,
            stage_fact,
            actor_id: actor_id.into(),
            evidence_ref: evidence_ref.into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: (self.clock_ms)(),
        })
    }
}
