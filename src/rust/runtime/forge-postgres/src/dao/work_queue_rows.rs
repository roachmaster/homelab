//! Row decoders and error/timestamp mappers for `PgWorkQueueStore`.

use crate::error::AdapterError;
use crate::io_client::{ColumnError, DatabaseRow};
use chrono::{DateTime, Utc};
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::{
    BlockKind, DefectEscapeRow, DoraMetricsView, IntakeKind, StageFact, StageFactRecord,
    TerminalOutcome, TocAuthorizationGateDwellRow, TocAuthorizationGateSummaryView, TocWipAgingRow,
    TransitionBlockDecision, WorkClaimWorkspaceBinding, WorkDependencyEdge, WorkItemKind,
    WorkItemRecord, WorkQueueError, WorkState,
};
use serde_json::Value;
use uuid::Uuid;

pub(super) fn ms_to_utc(ms: i64) -> Result<DateTime<Utc>, WorkQueueError> {
    DateTime::from_timestamp_millis(ms)
        .ok_or_else(|| WorkQueueError::Validation(format!("unix timestamp out of range: {ms}ms")))
}

pub(super) fn map_adapter_err(err: AdapterError) -> WorkQueueError {
    match err {
        AdapterError::AccessDenied(m) => WorkQueueError::Unauthorized(m),
        AdapterError::LeaseExpired(m) | AdapterError::OutcomeConflict(m) => {
            WorkQueueError::Conflict(m)
        }
        AdapterError::ResultMismatch(m) => WorkQueueError::Validation(m),
        AdapterError::Unavailable(m) | AdapterError::Protocol(m) => WorkQueueError::Store(m),
        AdapterError::Sql { state, message } => match state.as_deref() {
            Some("42501") => WorkQueueError::Unauthorized(message),
            Some("23505" | "40001" | "40P01") => WorkQueueError::Conflict(message),
            Some("23503" | "23514" | "22023") => WorkQueueError::Validation(message),
            _ => {
                WorkQueueError::Store(format!("[{}] {message}", state.as_deref().unwrap_or("sql")))
            }
        },
    }
}

fn col_err(err: ColumnError) -> WorkQueueError {
    WorkQueueError::Store(err.to_string())
}

pub(super) fn decode_work_item(row: &DatabaseRow) -> Result<WorkItemRecord, WorkQueueError> {
    let boundary_raw: String = row.try_get("visibility_boundary").map_err(col_err)?;
    let kind_raw: String = row.try_get("work_kind").map_err(col_err)?;
    let state_raw: String = row.try_get("work_state").map_err(col_err)?;
    let outcome_raw: Option<String> = row.try_get("terminal_outcome").map_err(col_err)?;
    let intake_raw: Option<String> = row.try_get("intake_kind").map_err(col_err)?;
    let claimed_at: Option<DateTime<Utc>> = row.try_get("claimed_at").map_err(col_err)?;
    let lease_expires_at: Option<DateTime<Utc>> =
        row.try_get("lease_expires_at").map_err(col_err)?;
    let state_entered_at: DateTime<Utc> = row.try_get("state_entered_at").map_err(col_err)?;
    let created_at: DateTime<Utc> = row.try_get("created_at").map_err(col_err)?;
    let updated_at: DateTime<Utc> = row.try_get("updated_at").map_err(col_err)?;
    let settled_at: Option<DateTime<Utc>> = row.try_get("settled_at").map_err(col_err)?;
    let touched_files: Vec<String> = row.try_get("touched_files").map_err(col_err)?;
    let metadata: Value = row.try_get("metadata").map_err(col_err)?;

    Ok(WorkItemRecord {
        work_item_id: row.try_get("work_item_id").map_err(col_err)?,
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        visibility_boundary: VisibilityBoundary::parse(&boundary_raw)
            .map_err(|e| WorkQueueError::Validation(e.to_string()))?,
        correlation_id: row.try_get("correlation_id").map_err(col_err)?,
        parent_work_item_id: row.try_get("parent_work_item_id").map_err(col_err)?,
        work_key: row.try_get("work_key").map_err(col_err)?,
        work_kind: WorkItemKind::parse(&kind_raw)?,
        title: row.try_get("title").map_err(col_err)?,
        work_state: WorkState::parse(&state_raw)?,
        terminal_outcome: outcome_raw
            .as_deref()
            .map(TerminalOutcome::parse)
            .transpose()?,
        candidate_tree_sha: row.try_get("candidate_tree_sha").map_err(col_err)?,
        candidate_commit_oid: row.try_get("candidate_commit_oid").map_err(col_err)?,
        owner_agent: row.try_get("owner_agent").map_err(col_err)?,
        policy_digest: row.try_get("policy_digest").map_err(col_err)?,
        base_rank: row.try_get("base_rank").map_err(col_err)?,
        enqueued_at_claim_seq: row.try_get("enqueued_at_claim_seq").map_err(col_err)?,
        required_capability: row.try_get("required_capability").map_err(col_err)?,
        claimed_by: row.try_get("claimed_by").map_err(col_err)?,
        claimed_at_ms: claimed_at.map(|dt| dt.timestamp_millis()),
        lease_token: row.try_get("lease_token").map_err(col_err)?,
        lease_expires_at_ms: lease_expires_at.map(|dt| dt.timestamp_millis()),
        touched_files,
        intake_kind: intake_raw.as_deref().map(IntakeKind::parse).transpose()?,
        idempotency_key: row.try_get("idempotency_key").map_err(col_err)?,
        version: row.try_get("version").map_err(col_err)?,
        state_entered_at_ms: state_entered_at.timestamp_millis(),
        created_at_ms: created_at.timestamp_millis(),
        updated_at_ms: updated_at.timestamp_millis(),
        settled_at_ms: settled_at.map(|dt| dt.timestamp_millis()),
        metadata,
    })
}

pub(super) fn decode_dependency(row: &DatabaseRow) -> Result<WorkDependencyEdge, WorkQueueError> {
    let fact_raw: String = row.try_get("required_stage_fact").map_err(col_err)?;
    let created_at: DateTime<Utc> = row.try_get("created_at").map_err(col_err)?;
    Ok(WorkDependencyEdge {
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        work_item_id: row.try_get("work_item_id").map_err(col_err)?,
        depends_on_work_item_id: row.try_get("depends_on_work_item_id").map_err(col_err)?,
        required_stage_fact: StageFact::parse(&fact_raw)?,
        created_at_ms: created_at.timestamp_millis(),
    })
}

pub(super) fn decode_stage_fact(row: &DatabaseRow) -> Result<StageFactRecord, WorkQueueError> {
    let boundary_raw: String = row.try_get("visibility_boundary").map_err(col_err)?;
    let fact_raw: String = row.try_get("stage_fact").map_err(col_err)?;
    let recorded_at: DateTime<Utc> = row.try_get("recorded_at").map_err(col_err)?;
    Ok(StageFactRecord {
        fact_id: row.try_get("fact_id").map_err(col_err)?,
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        visibility_boundary: VisibilityBoundary::parse(&boundary_raw)
            .map_err(|e| WorkQueueError::Validation(e.to_string()))?,
        candidate_tree_sha: row.try_get("candidate_tree_sha").map_err(col_err)?,
        candidate_commit_oid: row.try_get("candidate_commit_oid").map_err(col_err)?,
        work_item_id: row.try_get("work_item_id").map_err(col_err)?,
        stage_fact: StageFact::parse(&fact_raw)?,
        actor_id: row.try_get("actor_id").map_err(col_err)?,
        evidence_ref: row.try_get("evidence_ref").map_err(col_err)?,
        artifact_sha256: row.try_get("artifact_sha256").map_err(col_err)?,
        correlation_id: row.try_get("correlation_id").map_err(col_err)?,
        metadata: row.try_get("metadata").map_err(col_err)?,
        recorded_at_ms: recorded_at.timestamp_millis(),
    })
}

pub(super) fn decode_block_decision(
    row: &DatabaseRow,
) -> Result<TransitionBlockDecision, WorkQueueError> {
    let boundary_raw: String = row.try_get("visibility_boundary").map_err(col_err)?;
    let from_raw: Option<String> = row.try_get("from_state").map_err(col_err)?;
    let to_raw: Option<String> = row.try_get("to_state").map_err(col_err)?;
    let kind_raw: String = row.try_get("block_kind").map_err(col_err)?;
    let blocked_at: DateTime<Utc> = row.try_get("blocked_at").map_err(col_err)?;
    let resolved_at: Option<DateTime<Utc>> = row.try_get("resolved_at").map_err(col_err)?;
    Ok(TransitionBlockDecision {
        decision_id: row.try_get("decision_id").map_err(col_err)?,
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        visibility_boundary: VisibilityBoundary::parse(&boundary_raw)
            .map_err(|e| WorkQueueError::Validation(e.to_string()))?,
        work_item_id: row.try_get("work_item_id").map_err(col_err)?,
        correlation_id: row.try_get("correlation_id").map_err(col_err)?,
        transition: row.try_get("transition").map_err(col_err)?,
        from_state: from_raw.as_deref().map(WorkState::parse).transpose()?,
        to_state: to_raw.as_deref().map(WorkState::parse).transpose()?,
        block_kind: BlockKind::parse(&kind_raw)?,
        rule_id: row.try_get("rule_id").map_err(col_err)?,
        policy_version: row.try_get("policy_version").map_err(col_err)?,
        evidence_ref: row.try_get("evidence_ref").map_err(col_err)?,
        resolution: row.try_get("resolution").map_err(col_err)?,
        blocked_at_ms: blocked_at.timestamp_millis(),
        resolved_at_ms: resolved_at.map(|dt| dt.timestamp_millis()),
        resolved_by: row.try_get("resolved_by").map_err(col_err)?,
        metadata: row.try_get("metadata").map_err(col_err)?,
    })
}

pub(super) fn decode_open_block_summary(
    row: &DatabaseRow,
) -> Result<(Uuid, BlockKind, String), WorkQueueError> {
    let decision_id: Uuid = row.try_get("decision_id").map_err(col_err)?;
    let kind_raw: String = row.try_get("block_kind").map_err(col_err)?;
    let rule_id: String = row.try_get("rule_id").map_err(col_err)?;
    Ok((decision_id, BlockKind::parse(&kind_raw)?, rule_id))
}

pub(super) fn decode_claim_workspace_binding(
    row: &DatabaseRow,
) -> Result<WorkClaimWorkspaceBinding, WorkQueueError> {
    let boundary_raw: String = row.try_get("visibility_boundary").map_err(col_err)?;
    let claimed_at: DateTime<Utc> = row.try_get("claimed_at").map_err(col_err)?;
    Ok(WorkClaimWorkspaceBinding {
        claim_id: row.try_get("claim_id").map_err(col_err)?,
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        visibility_boundary: VisibilityBoundary::parse(&boundary_raw)
            .map_err(|e| WorkQueueError::Validation(e.to_string()))?,
        work_item_id: row.try_get("work_item_id").map_err(col_err)?,
        claimed_by: row.try_get("claimed_by").map_err(col_err)?,
        workspace_order_lease: row.try_get("workspace_order_lease").map_err(col_err)?,
        writer_job_uid: row.try_get("writer_job_uid").map_err(col_err)?,
        claimed_at_ms: claimed_at.timestamp_millis(),
    })
}

pub(super) fn decode_dora_metrics(row: &DatabaseRow) -> Result<DoraMetricsView, WorkQueueError> {
    Ok(DoraMetricsView {
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        deployment_count: row.try_get("deployment_count").map_err(col_err)?,
        active_span_days: row.try_get("active_span_days").map_err(col_err)?,
        deployment_frequency_per_day: row
            .try_get("deployment_frequency_per_day")
            .map_err(col_err)?,
        lead_time_seconds_avg: row.try_get("lead_time_seconds_avg").map_err(col_err)?,
        lead_time_seconds_p50: row.try_get("lead_time_seconds_p50").map_err(col_err)?,
        failed_deployment_count: row.try_get("failed_deployment_count").map_err(col_err)?,
        change_fail_percentage: row.try_get("change_fail_percentage").map_err(col_err)?,
        recovered_failure_count: row.try_get("recovered_failure_count").map_err(col_err)?,
        failed_deployment_recovery_seconds_avg: row
            .try_get("failed_deployment_recovery_seconds_avg")
            .map_err(col_err)?,
        failed_deployment_recovery_seconds_p50: row
            .try_get("failed_deployment_recovery_seconds_p50")
            .map_err(col_err)?,
        rework_deployment_count: row.try_get("rework_deployment_count").map_err(col_err)?,
        deployment_rework_rate_percentage: row
            .try_get("deployment_rework_rate_percentage")
            .map_err(col_err)?,
    })
}

pub(super) fn decode_toc_wip_aging(row: &DatabaseRow) -> Result<TocWipAgingRow, WorkQueueError> {
    let state_raw: String = row.try_get("work_state").map_err(col_err)?;
    let oldest_entered_at: DateTime<Utc> = row.try_get("oldest_entered_at").map_err(col_err)?;
    Ok(TocWipAgingRow {
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        work_state: WorkState::parse(&state_raw)?,
        wip_count: row.try_get("wip_count").map_err(col_err)?,
        min_dwell_seconds: row.try_get("min_dwell_seconds").map_err(col_err)?,
        avg_dwell_seconds: row.try_get("avg_dwell_seconds").map_err(col_err)?,
        max_dwell_seconds: row.try_get("max_dwell_seconds").map_err(col_err)?,
        p95_dwell_seconds: row.try_get("p95_dwell_seconds").map_err(col_err)?,
        oldest_entered_at_unix_ms: oldest_entered_at.timestamp_millis(),
    })
}

pub(super) fn decode_toc_gate_summary(
    row: &DatabaseRow,
) -> Result<TocAuthorizationGateSummaryView, WorkQueueError> {
    Ok(TocAuthorizationGateSummaryView {
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        total_gate_decisions: row.try_get("total_gate_decisions").map_err(col_err)?,
        open_gate_decisions: row.try_get("open_gate_decisions").map_err(col_err)?,
        resolved_gate_decisions: row.try_get("resolved_gate_decisions").map_err(col_err)?,
        total_wait_dwell_seconds: row.try_get("total_wait_dwell_seconds").map_err(col_err)?,
        avg_wait_dwell_seconds: row.try_get("avg_wait_dwell_seconds").map_err(col_err)?,
        max_wait_dwell_seconds: row.try_get("max_wait_dwell_seconds").map_err(col_err)?,
        p95_wait_dwell_seconds: row.try_get("p95_wait_dwell_seconds").map_err(col_err)?,
    })
}

pub(super) fn decode_toc_gate_dwell(
    row: &DatabaseRow,
) -> Result<TocAuthorizationGateDwellRow, WorkQueueError> {
    let blocked_at: DateTime<Utc> = row.try_get("blocked_at").map_err(col_err)?;
    let resolved_at: Option<DateTime<Utc>> = row.try_get("resolved_at").map_err(col_err)?;
    Ok(TocAuthorizationGateDwellRow {
        decision_id: row.try_get("decision_id").map_err(col_err)?,
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        work_item_id: row.try_get("work_item_id").map_err(col_err)?,
        transition: row.try_get("transition").map_err(col_err)?,
        rule_id: row.try_get("rule_id").map_err(col_err)?,
        policy_version: row.try_get("policy_version").map_err(col_err)?,
        blocked_at_unix_ms: blocked_at.timestamp_millis(),
        resolved_at_unix_ms: resolved_at.map(|dt| dt.timestamp_millis()),
        is_open: row.try_get("is_open").map_err(col_err)?,
        wait_dwell_seconds: row.try_get("wait_dwell_seconds").map_err(col_err)?,
    })
}

pub(super) fn decode_defect_escape(row: &DatabaseRow) -> Result<DefectEscapeRow, WorkQueueError> {
    Ok(DefectEscapeRow {
        owner_id: row.try_get("owner_id").map_err(col_err)?,
        project_alias: row.try_get("project_alias").map_err(col_err)?,
        expected_catch_stage: row.try_get("expected_catch_stage").map_err(col_err)?,
        caught_at_stage: row.try_get("caught_at_stage").map_err(col_err)?,
        defect_code: row.try_get("defect_code").map_err(col_err)?,
        defect_category: row.try_get("defect_category").map_err(col_err)?,
        defect_count: row.try_get("defect_count").map_err(col_err)?,
        escaped_count: row.try_get("escaped_count").map_err(col_err)?,
    })
}
