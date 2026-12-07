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
