//! Mission Control MCP contract: typed request/response sums, error taxonomy,
//! consumer-owned port, tool registry, prompt template, and JSON codec.

mod codec;
mod error;
mod port;
mod prompt;
mod registry;
mod request;
mod response;

#[cfg(test)]
mod tests;

pub use codec::{parse_tool_call, response_to_json};
pub use error::McError;
pub use port::MissionControlPort;
pub use prompt::TASK_AUTHORING_PROMPT;
pub use registry::{tool_descriptor, ToolDescriptor, TOOLS};
pub use request::{
    Decide, DoraMetricsQuery, DrivePacketKind, DrivePacketNotify, McRequest, TocTelemetryQuery,
    WorkSubmit, DORA_METRICS_TOOL, DRIVE_PACKET_NOTIFY_DESTINATION, DRIVE_PACKET_NOTIFY_TOOL,
    TOC_TELEMETRY_TOOL, WORK_SUBMIT_DESTINATION, WORK_SUBMIT_TOOL,
};
pub use response::{
    DefectEscapeView, DoraMetricsView, DrivePacketReceipt, EventView, McResponse,
    TocAuthorizationGateDwellView, TocAuthorizationGateSummaryView, TocTelemetryView,
    TocWipAgingView, WorkView, WorkflowView,
};
