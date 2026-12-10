//! Mission Control MCP contracts, database gateway and transport host.
//! The default library contains only the portable contract and boot registrar.
//! Enable `db` for the database gateway or `host` for the stdio/HTTP server.

mod api;
pub mod boot;
pub use api::contract;

#[cfg(feature = "db")]
pub mod db;
#[cfg(feature = "host")]
pub mod host;

pub use contract::{
    parse_tool_call, response_to_json, tool_descriptor, Decide, DrivePacketKind, DrivePacketNotify,
    DrivePacketReceipt, EventView, McError, McRequest, McResponse, MissionControlPort,
    ToolDescriptor, WorkSubmit, WorkView, WorkflowView, DRIVE_PACKET_NOTIFY_DESTINATION,
    DRIVE_PACKET_NOTIFY_TOOL, TASK_AUTHORING_PROMPT, TOOLS, WORK_SUBMIT_DESTINATION,
    WORK_SUBMIT_TOOL,
};
