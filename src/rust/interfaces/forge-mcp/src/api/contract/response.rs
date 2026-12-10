//! Typed Mission Control MCP response sum and read-only view DTOs.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McResponse {
    Work(WorkView),
    Workflow(WorkflowView),
    Events(Vec<EventView>),
    Submitted { task_id: String },
    Cancelled { task_id: String },
    Decided { task_id: String },
    DrivePacketNotified(DrivePacketReceipt),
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
