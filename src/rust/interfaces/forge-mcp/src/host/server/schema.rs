//! JSON argument schemas for the exposed Mission Control tools.

use serde_json::{json, Map, Value};

/// JSON Schema (as a serde_json object) for one tool's arguments.
pub fn input_schema(name: &str) -> Map<String, Value> {
    let schema = match name {
        "forge.work_get" => json!({
            "type": "object",
            "properties": { "task_id": { "type": "string" } },
            "required": ["task_id"]
        }),
        "forge.workflow_get" => json!({
            "type": "object",
            "properties": { "workflow_id": { "type": "string" } },
            "required": ["workflow_id"]
        }),
        "forge.events_list" => json!({
            "type": "object",
            "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }
        }),
        crate::WORK_SUBMIT_TOOL => crate::WorkSubmit::input_schema(),
        crate::DRIVE_PACKET_NOTIFY_TOOL => crate::DrivePacketNotify::input_schema(),
        crate::DORA_METRICS_TOOL => crate::DoraMetricsQuery::input_schema(),
        crate::TOC_TELEMETRY_TOOL => crate::TocTelemetryQuery::input_schema(),
        "forge.work_cancel" => json!({
            "type": "object",
            "properties": {
                "task_id": { "type": "string" },
                "expected_revision": { "type": "integer" }
            },
            "required": ["task_id", "expected_revision"]
        }),
        "forge.decide" => json!({
            "type": "object",
            "properties": {
                "task_id": { "type": "string" },
                "expected_revision": { "type": "integer" },
                "project_alias": {"type":"string"},
                "plan_attempt_id": {"type":"string","format":"uuid"},
                "plan_sha256": {"type":"string","pattern":"^[0-9a-f]{64}$"},
                "agent_profile": {"type":"string"},
                "note": {"type":"string","maxLength":2048,"description":"Required for a revision request."},
                "approve": { "type": "boolean" },
                "idempotency_key": { "type": "string" }
            },
            "required": ["project_alias","task_id", "expected_revision", "plan_attempt_id","plan_sha256","agent_profile","approve", "idempotency_key"]
        }),
        _ => json!({ "type": "object" }),
    };
    schema.as_object().cloned().unwrap_or_default()
}
