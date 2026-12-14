//! MCP tool-call argument parsing and structured JSON response serialization.

use super::error::McError;
use super::request::{
    Decide, DoraMetricsQuery, DrivePacketNotify, McRequest, TocTelemetryQuery, WorkSubmit,
    DORA_METRICS_TOOL, DRIVE_PACKET_NOTIFY_TOOL, TOC_TELEMETRY_TOOL, WORK_SUBMIT_TOOL,
};
use super::response::McResponse;
use serde_json::{json, Map, Value};

fn req_str(args: &Map<String, Value>, key: &str) -> Result<String, McError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| McError::InvalidArgs {
            detail: format!("missing string field '{key}'"),
        })
}

fn req_u64(args: &Map<String, Value>, key: &str) -> Result<u64, McError> {
    args.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| McError::InvalidArgs {
            detail: format!("missing integer field '{key}'"),
        })
}

/// Translate one MCP tool call (name + JSON arguments) into a port
/// request. Unknown tools and malformed arguments are `InvalidArgs`,
/// rejected here — before any port effect (rejection before effect).
pub fn parse_tool_call(name: &str, args: &Value) -> Result<McRequest, McError> {
    let obj = args.as_object().cloned().unwrap_or_default();
    match name {
        "forge.work_get" => Ok(McRequest::WorkGet {
            task_id: req_str(&obj, "task_id")?,
        }),
        "forge.workflow_get" => Ok(McRequest::WorkflowGet {
            workflow_id: req_str(&obj, "workflow_id")?,
        }),
        "forge.events_list" => {
            let limit = obj.get("limit").and_then(Value::as_u64).unwrap_or(50) as u32;
            Ok(McRequest::EventsList {
                limit: limit.clamp(1, 500),
            })
        }
        WORK_SUBMIT_TOOL => {
            let submit: WorkSubmit =
                serde_json::from_value(args.clone()).map_err(|e| McError::InvalidArgs {
                    detail: format!("work_submit payload: {e}"),
                })?;
            Ok(McRequest::WorkSubmit(Box::new(submit)))
        }
        "forge.work_cancel" => Ok(McRequest::WorkCancel {
            project_alias: req_str(&obj, "project_alias")?,
            task_id: req_str(&obj, "task_id")?,
            expected_revision: req_u64(&obj, "expected_revision")?,
        }),
        "forge.decide" => {
            let decide: Decide =
                serde_json::from_value(args.clone()).map_err(|e| McError::InvalidArgs {
                    detail: format!("decide payload: {e}"),
                })?;
            decide
                .validate_note()
                .map_err(|message| McError::InvalidArgs {
                    detail: message.into(),
                })?;
            Ok(McRequest::Decide(Box::new(decide)))
        }
        DRIVE_PACKET_NOTIFY_TOOL => {
            let notify: DrivePacketNotify =
                serde_json::from_value(args.clone()).map_err(|e| McError::InvalidArgs {
                    detail: format!("drive_packet_notify payload: {e}"),
                })?;
            notify.validate().map_err(|message| McError::InvalidArgs {
                detail: message.into(),
            })?;
            Ok(McRequest::DrivePacketNotify(Box::new(notify)))
        }
        DORA_METRICS_TOOL => {
            let query: DoraMetricsQuery =
                serde_json::from_value(args.clone()).map_err(|e| McError::InvalidArgs {
                    detail: format!("dora_metrics payload: {e}"),
                })?;
            query.validate().map_err(|message| McError::InvalidArgs {
                detail: message.into(),
            })?;
            Ok(McRequest::DoraMetrics(query))
        }
        TOC_TELEMETRY_TOOL => {
            let query: TocTelemetryQuery =
                serde_json::from_value(args.clone()).map_err(|e| McError::InvalidArgs {
                    detail: format!("toc_telemetry payload: {e}"),
                })?;
            query.validate().map_err(|message| McError::InvalidArgs {
                detail: message.into(),
            })?;
            Ok(McRequest::TocTelemetry(query))
        }
        _ => Err(McError::InvalidArgs {
            detail: format!("unknown tool '{name}'"),
        }),
    }
}

/// Serialize a port response as the tool result's structured content.
pub fn response_to_json(response: &McResponse) -> Value {
    match response {
        McResponse::Work(w) => json!({ "work": w }),
        McResponse::Workflow(w) => json!({ "workflow": w }),
        McResponse::Events(events) => json!({ "events": events }),
        McResponse::Submitted { task_id } => json!({ "submitted": { "task_id": task_id } }),
        McResponse::Cancelled { task_id } => json!({ "cancelled": { "task_id": task_id } }),
        McResponse::Decided { task_id } => json!({ "decided": { "task_id": task_id } }),
        McResponse::DrivePacketNotified(receipt) => json!({ "drive_packet": receipt }),
        McResponse::DoraMetrics(view) => json!({ "dora_metrics": view }),
        McResponse::TocTelemetry(view) => json!({ "toc_telemetry": view }),
    }
}
