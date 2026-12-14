//! In-memory fake backend: canned Mission Control state for demos and
//! tests. This is the default backend — selecting it has zero external
//! effects, per the Forge wiring rule that an unused default must do
//! nothing.

use crate::{
    DefectEscapeView, DoraMetricsView, DrivePacketReceipt, EventView, McError, McRequest,
    McResponse, MissionControlPort, TocAuthorizationGateDwellView, TocAuthorizationGateSummaryView,
    TocTelemetryView, TocWipAgingView, WorkView, WorkflowView,
};

pub struct FakePort;

impl MissionControlPort for FakePort {
    async fn execute(&self, request: McRequest) -> Result<McResponse, McError> {
        match request {
            McRequest::WorkGet { task_id } => Ok(McResponse::Work(WorkView {
                task_id,
                status: "awaiting_review".into(),
                agent_profile: "muse-db-primary".into(),
                base_revision: "0070e78f9b567ccffcc7a7fdd8c9caeaf44275ff".into(),
            })),
            McRequest::WorkflowGet { workflow_id } => Ok(McResponse::Workflow(WorkflowView {
                workflow_id,
                phase: "implement".into(),
                enabled: true,
            })),
            McRequest::EventsList { limit } => {
                let kinds = [
                    "submitted",
                    "review_decided",
                    "started",
                    "queued",
                    "progress",
                ];
                let events = (0..limit.min(5))
                    .map(|i| EventView {
                        sequence: 2000 - i as u64,
                        kind: kinds[i as usize % kinds.len()].into(),
                        task_id: Some("6fdff749-0000-4000-8000-000000000000".into()),
                    })
                    .collect();
                Ok(McResponse::Events(events))
            }
            McRequest::WorkSubmit(_) => Ok(McResponse::Submitted {
                task_id: uuid::Uuid::new_v4().to_string(),
            }),
            McRequest::WorkCancel { task_id, .. } => Ok(McResponse::Cancelled { task_id }),
            McRequest::Decide(d) => Ok(McResponse::Decided { task_id: d.task_id }),
            McRequest::DrivePacketNotify(notify) => {
                Ok(McResponse::DrivePacketNotified(DrivePacketReceipt {
                    correlation_id: uuid::Uuid::new_v4().to_string(),
                    sub_event_id: uuid::Uuid::new_v4().to_string(),
                    project_alias: notify.project_alias,
                    packet_kind: notify.packet_kind.as_str().into(),
                    current_stage: format!("drive.{}", notify.packet_kind.as_str()),
                    assigned_queue: "mac.drive.ingest".into(),
                    manifest_sha256: notify.packet_sha256,
                    status: "queued".into(),
                    sequence: 1,
                }))
            }
            McRequest::DoraMetrics(query) => Ok(McResponse::DoraMetrics(DoraMetricsView {
                owner_id: query.owner_id,
                project_alias: query.project_alias,
                deployment_count: 2,
                active_span_days: 1.0,
                deployment_frequency_per_day: 2.0,
                lead_time_seconds_avg: Some(90.0),
                lead_time_seconds_p50: Some(90.0),
                failed_deployment_count: 1,
                change_fail_percentage: Some(50.0),
                recovered_failure_count: 1,
                failed_deployment_recovery_seconds_avg: Some(240.0),
                failed_deployment_recovery_seconds_p50: Some(240.0),
                rework_deployment_count: 1,
                deployment_rework_rate_percentage: Some(50.0),
            })),
            McRequest::TocTelemetry(query) => {
                let mut dwell = vec![
                    TocAuthorizationGateDwellView {
                        decision_id: "00000000-0000-4000-8000-000000000101".into(),
                        owner_id: query.owner_id.clone(),
                        project_alias: query.project_alias.clone(),
                        work_item_id: "00000000-0000-4000-8000-000000000201".into(),
                        transition: "stage3_rc->stage4_qa".into(),
                        rule_id: "gate.owner_signoff".into(),
                        policy_version: "sdlc-v1".into(),
                        blocked_at_unix_ms: 1_797_100_070_000,
                        resolved_at_unix_ms: Some(1_797_100_100_000),
                        is_open: false,
                        wait_dwell_seconds: 30.0,
                    },
                    TocAuthorizationGateDwellView {
                        decision_id: "00000000-0000-4000-8000-000000000102".into(),
                        owner_id: query.owner_id.clone(),
                        project_alias: query.project_alias.clone(),
                        work_item_id: "00000000-0000-4000-8000-000000000202".into(),
                        transition: "queued->in_progress".into(),
                        rule_id: "gate.release_window".into(),
                        policy_version: "sdlc-v1".into(),
                        blocked_at_unix_ms: 1_797_100_300_000,
                        resolved_at_unix_ms: None,
                        is_open: true,
                        wait_dwell_seconds: 100.0,
                    },
                ];
                if !query.include_resolved_gates {
                    dwell.retain(|row| row.is_open);
                }
                Ok(McResponse::TocTelemetry(TocTelemetryView {
                    owner_id: query.owner_id.clone(),
                    project_alias: query.project_alias.clone(),
                    wip_aging: vec![TocWipAgingView {
                        owner_id: query.owner_id.clone(),
                        project_alias: query.project_alias.clone(),
                        work_state: "stage3_rc".into(),
                        wip_count: 1,
                        min_dwell_seconds: 45.0,
                        avg_dwell_seconds: 45.0,
                        max_dwell_seconds: 45.0,
                        p95_dwell_seconds: 45.0,
                        oldest_entered_at_unix_ms: 1_797_100_055_000,
                    }],
                    authorization_gate_summary: TocAuthorizationGateSummaryView {
                        owner_id: query.owner_id.clone(),
                        project_alias: query.project_alias.clone(),
                        total_gate_decisions: 2,
                        open_gate_decisions: 1,
                        resolved_gate_decisions: 1,
                        total_wait_dwell_seconds: 130.0,
                        avg_wait_dwell_seconds: Some(65.0),
                        max_wait_dwell_seconds: Some(100.0),
                        p95_wait_dwell_seconds: Some(96.5),
                    },
                    authorization_gate_dwell: dwell,
                    defect_escapes: vec![DefectEscapeView {
                        owner_id: query.owner_id,
                        project_alias: query.project_alias,
                        expected_catch_stage: "stage1_verify".into(),
                        caught_at_stage: "stage4_qa".into(),
                        defect_code: "GOV-03".into(),
                        defect_category: "GOV".into(),
                        defect_count: 1,
                        escaped_count: 1,
                    }],
                }))
            }
        }
    }
}
