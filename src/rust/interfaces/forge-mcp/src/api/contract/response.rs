//! Typed Mission Control MCP response sum and read-only view DTOs.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq)]
pub enum McResponse {
    Work(WorkView),
    Workflow(WorkflowView),
    Events(Vec<EventView>),
    Submitted { task_id: String },
    Cancelled { task_id: String },
    Decided { task_id: String },
    DrivePacketNotified(DrivePacketReceipt),
    DoraMetrics(DoraMetricsView),
    TocTelemetry(TocTelemetryView),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrivePacketReceipt {
    pub correlation_id: String,
    pub sub_event_id: String,
    pub project_alias: String,
    pub packet_kind: String,
    pub current_stage: String,
    pub assigned_queue: String,
    pub manifest_sha256: String,
    pub status: String,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkView {
    pub task_id: String,
    pub status: String,
    pub agent_profile: String,
    pub base_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowView {
    pub workflow_id: String,
    pub phase: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventView {
    pub sequence: u64,
    pub kind: String,
    pub task_id: Option<String>,
}

/// DORA-5 metrics view matching `forge_kernel.dora_metrics_v` (migration `0090`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DoraMetricsView {
    pub owner_id: String,
    pub project_alias: String,
    pub deployment_count: i64,
    pub active_span_days: f64,
    pub deployment_frequency_per_day: f64,
    pub lead_time_seconds_avg: Option<f64>,
    pub lead_time_seconds_p50: Option<f64>,
    pub failed_deployment_count: i64,
    pub change_fail_percentage: Option<f64>,
    pub recovered_failure_count: i64,
    pub failed_deployment_recovery_seconds_avg: Option<f64>,
    pub failed_deployment_recovery_seconds_p50: Option<f64>,
    pub rework_deployment_count: i64,
    pub deployment_rework_rate_percentage: Option<f64>,
}

impl DoraMetricsView {
    pub fn empty(owner_id: impl Into<String>, project_alias: impl Into<String>) -> Self {
        Self {
            owner_id: owner_id.into(),
            project_alias: project_alias.into(),
            deployment_count: 0,
            active_span_days: 0.0,
            deployment_frequency_per_day: 0.0,
            lead_time_seconds_avg: None,
            lead_time_seconds_p50: None,
            failed_deployment_count: 0,
            change_fail_percentage: None,
            recovered_failure_count: 0,
            failed_deployment_recovery_seconds_avg: None,
            failed_deployment_recovery_seconds_p50: None,
            rework_deployment_count: 0,
            deployment_rework_rate_percentage: None,
        }
    }
}

/// Active WIP aging row matching `forge_kernel.toc_wip_aging_v`.
/// `work_state` is strictly from the locked non-terminal 6-state set (never `authorization_wait`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TocWipAgingView {
    pub owner_id: String,
    pub project_alias: String,
    pub work_state: String,
    pub wip_count: i64,
    pub min_dwell_seconds: f64,
    pub avg_dwell_seconds: f64,
    pub max_dwell_seconds: f64,
    pub p95_dwell_seconds: f64,
    pub oldest_entered_at_unix_ms: i64,
}

/// Per-decision authorization-gate wait interval matching `forge_kernel.toc_authorization_gate_dwell_v`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TocAuthorizationGateDwellView {
    pub decision_id: String,
    pub owner_id: String,
    pub project_alias: String,
    pub work_item_id: String,
    pub transition: String,
    pub rule_id: String,
    pub policy_version: String,
    pub blocked_at_unix_ms: i64,
    pub resolved_at_unix_ms: Option<i64>,
    pub is_open: bool,
    pub wait_dwell_seconds: f64,
}

/// Aggregate authorization-gate wait summary matching `forge_kernel.toc_authorization_gate_summary_v`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TocAuthorizationGateSummaryView {
    pub owner_id: String,
    pub project_alias: String,
    pub total_gate_decisions: i64,
    pub open_gate_decisions: i64,
    pub resolved_gate_decisions: i64,
    pub total_wait_dwell_seconds: f64,
    pub avg_wait_dwell_seconds: Option<f64>,
    pub max_wait_dwell_seconds: Option<f64>,
    pub p95_wait_dwell_seconds: Option<f64>,
}

impl TocAuthorizationGateSummaryView {
    pub fn empty(owner_id: impl Into<String>, project_alias: impl Into<String>) -> Self {
        Self {
            owner_id: owner_id.into(),
            project_alias: project_alias.into(),
            total_gate_decisions: 0,
            open_gate_decisions: 0,
            resolved_gate_decisions: 0,
            total_wait_dwell_seconds: 0.0,
            avg_wait_dwell_seconds: None,
            max_wait_dwell_seconds: None,
            p95_wait_dwell_seconds: None,
        }
    }
}

/// Defect escape cluster matching `forge_kernel.defect_escape_distribution_v`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefectEscapeView {
    pub owner_id: String,
    pub project_alias: String,
    pub expected_catch_stage: String,
    pub caught_at_stage: String,
    pub defect_code: String,
    pub defect_category: String,
    pub defect_count: i64,
    pub escaped_count: i64,
}

/// Composite TOC + defect-escape view over the `0090` schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TocTelemetryView {
    pub owner_id: String,
    pub project_alias: String,
    pub wip_aging: Vec<TocWipAgingView>,
    pub authorization_gate_summary: TocAuthorizationGateSummaryView,
    pub authorization_gate_dwell: Vec<TocAuthorizationGateDwellView>,
    pub defect_escapes: Vec<DefectEscapeView>,
}
