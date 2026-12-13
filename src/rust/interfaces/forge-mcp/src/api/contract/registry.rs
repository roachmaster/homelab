//! Static MCP tool registry descriptors.

use super::request::{DORA_METRICS_TOOL, DRIVE_PACKET_NOTIFY_TOOL, TOC_TELEMETRY_TOOL};

/// Static description of one MCP tool. The registry is data, so the
/// protocol layer, the help surface, and the contract tests all derive
/// from the same descriptors — no drift between docs and behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolDescriptor {
    pub name: &'static str,
    pub read_only: bool,
    pub destructive: bool,
    pub summary: &'static str,
}

pub const TOOLS: &[ToolDescriptor] = &[
    ToolDescriptor {
        name: "forge.work_get",
        read_only: true,
        destructive: false,
        summary: "Read one task's status, profile, and base revision.",
    },
    ToolDescriptor {
        name: "forge.workflow_get",
        read_only: true,
        destructive: false,
        summary: "Read one workflow's phase and enabled state.",
    },
    ToolDescriptor {
        name: "forge.events_list",
        read_only: true,
        destructive: false,
        summary: "List recent Forge lifecycle events, newest first.",
    },
    ToolDescriptor {
        name: "forge.work_submit",
        read_only: false,
        destructive: false,
        summary: "Submit new work through the runner dispatch API.",
    },
    ToolDescriptor {
        name: "forge.work_cancel",
        read_only: false,
        destructive: true,
        summary: "Cancel a workflow by its root task.",
    },
    ToolDescriptor {
        name: "forge.decide",
        read_only: false,
        destructive: true,
        summary: "Approve (resume) or send back (revise) a plan through the runner dispatch API.",
    },
    ToolDescriptor {
        name: DRIVE_PACKET_NOTIFY_TOOL,
        read_only: false,
        destructive: false,
        summary: "Notify Mission Control of a staged Google Drive packet.",
    },
    ToolDescriptor {
        name: DORA_METRICS_TOOL,
        read_only: true,
        destructive: false,
        summary: "Read DORA-5 delivery metrics computed from 0090 stage facts and defects.",
    },
    ToolDescriptor {
        name: TOC_TELEMETRY_TOOL,
        read_only: true,
        destructive: false,
        summary: "Read TOC WIP aging, authorization-gate wait dwell, and defect escape clusters.",
    },
];

pub fn tool_descriptor(name: &str) -> Option<&'static ToolDescriptor> {
    TOOLS.iter().find(|t| t.name == name)
}
