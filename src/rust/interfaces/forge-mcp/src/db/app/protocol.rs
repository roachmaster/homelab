//! MCP protocol constants, authentication contract, tool schemas, concurrency
//! slots, and JSON cell formatting.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::db::auth::Principal;
use crate::db::backend::Cell;

pub const SERVER_NAME: &str = "homelab-mcp-postgres";
pub const SERVER_VERSION: &str = "0.1.0";
pub const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
pub const MCP_PATH: &str = "/mcp";
pub const PRESENCE_PATH: &str = "/internal/agent-presence";
pub const MAX_BODY_BYTES: usize = 64 * 1024;

pub trait Authenticator: Send + Sync {
    fn authenticate(&self, headers: &[(String, String)]) -> Option<Principal>;
    fn error(&self) -> Option<String>;
}

impl Authenticator for crate::db::auth::BearerTokenAuth {
    fn authenticate(&self, headers: &[(String, String)]) -> Option<Principal> {
        crate::db::auth::BearerTokenAuth::authenticate(self, headers)
    }

    fn error(&self) -> Option<String> {
        crate::db::auth::BearerTokenAuth::error(self)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ResultView {
    Compact,
    Structured,
    Full,
}

impl ResultView {
    pub(super) fn parse(value: Option<&Value>) -> Result<Self, &'static str> {
        match value {
            None => Ok(Self::Compact),
            Some(v) => match v.as_str() {
                Some("compact") => Ok(Self::Compact),
                Some("structured") => Ok(Self::Structured),
                Some("full") => Ok(Self::Full),
                _ => Err("view must be compact, structured or full"),
            },
        }
    }

    pub(super) fn result(self, payload: Value) -> Value {
        match self {
            Self::Compact => {
                json!({"content":[{"type":"text","text":payload.to_string()}], "isError":false})
            }
            Self::Structured => json!({"content":[], "structuredContent":payload, "isError":false}),
            Self::Full => json!({"content":[{"type":"text","text":payload.to_string()}],
                                 "structuredContent":payload, "isError":false}),
        }
    }
}

pub(crate) fn view_property() -> Value {
    json!({"type":"string","enum":["compact","structured","full"],
           "description":"compact: JSON text (default); structured: one object; full: legacy metadata and both forms."})
}

pub fn tools_json() -> Value {
    json!([
        {
            "name": "query",
            "title": "Run a read-only SQL query",
            "description": "Read-only SQL. Select the fields you need. Use a unique ORDER BY for paging and pass next_cursor with the same SQL and page size.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": view_property(),
                    "sql": {"type": "string", "description": "A single read-only SQL statement."},
                    "page_size": {"type": "integer", "minimum": 1,
                                  "description": "Rows requested. Compact pages default to at most 10."},
                    "cursor": {"type": "string",
                               "description": "next_cursor from the previous page of this same sql."},
                },
                "required": ["sql"],
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true,
                            "openWorldHint": false},
        },
        {
            "name": "list_tables",
            "title": "List readable tables",
            "description": "List tables and views this server's database role can read. Paginated like query: pass next_cursor back as cursor with the same schema filter.",
            "inputSchema": {
                "type": "object",
                "properties": {"view":view_property(), "schema": {"type": "string", "description": "Optional schema filter."},
                               "page_size": {"type": "integer", "minimum": 1},
                               "cursor": {"type": "string"}},
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true,
                            "openWorldHint": false},
        },
        {
            "name": "describe_table",
            "title": "Describe a table",
            "description": "List the columns, types and nullability of one readable table or view.",
            "inputSchema": {
                "type": "object",
                "properties": {"view":view_property(), "schema": {"type": "string"}, "table": {"type": "string"}},
                "required": ["schema", "table"],
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true,
                            "openWorldHint": false},
        },
        {
            "name": "get_task",
            "description": "Read a Forge task by ID. Start with its brief. Request assignment or metadata only when needed.",
            "inputSchema": {"type":"object","properties":{
                "id":{"type":"string","format":"uuid"},
                "section":{"type":"string","enum":["brief","assignment","metadata"]},
                "view":view_property()
            },"required":["id"],"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
        },
    ])
}

pub fn heartbeat_tool_json() -> Value {
    json!({
        "name": "heartbeat",
        "title": "Report this authenticated agent connection",
        "description": "Record connection presence for the administrator-mapped authenticated client. Call every 60 seconds while connected; presence becomes stale after 180 seconds. This never advertises execution readiness or changes PostgreSQL.",
        "inputSchema": {"type": "object", "properties": {"view":view_property()}, "additionalProperties": false},
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true,
                        "openWorldHint": false},
    })
}

pub(super) fn tool_scopes(name: &str) -> Option<&'static str> {
    match name {
        "query"
        | "list_tables"
        | "describe_table"
        | "get_task"
        | "heartbeat"
        | "forge.work_cancel"
        | "forge.decide"
        | crate::WORK_SUBMIT_TOOL
        | crate::DRIVE_PACKET_NOTIFY_TOOL => Some("read"),
        _ => None,
    }
}

pub fn result_response(request_id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": request_id, "result": result})
}

pub fn error_response(request_id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": request_id, "error": {"code": code, "message": message}})
}

pub fn tool_error(message: &str) -> Value {
    json!({"content": [{"type": "text", "text": message}], "isError": true})
}

/// A counting semaphore with a timed acquire (Python's
/// threading.BoundedSemaphore).
pub struct Slots {
    state: Mutex<usize>,
    released: Condvar,
    max: usize,
}

impl Slots {
    pub fn new(max: usize) -> Self {
        Slots {
            state: Mutex::new(0),
            released: Condvar::new(),
            max,
        }
    }

    pub fn acquire(&self, timeout: Duration) -> Option<SlotGuard<'_>> {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().expect("slots lock");
        loop {
            if *state < self.max {
                *state += 1;
                return Some(SlotGuard { slots: self });
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (guard, _) = self
                .released
                .wait_timeout(state, remaining)
                .expect("slots lock");
            state = guard;
        }
    }
}

pub struct SlotGuard<'a> {
    slots: &'a Slots,
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.slots.state.lock().expect("slots lock");
        *state -= 1;
        self.slots.released.notify_one();
    }
}

/// json_value() from mcp_server.py: convert one cell to its JSON
/// form, truncating long text at `max_chars`.
pub fn json_value(cell: &Cell, max_chars: usize) -> Value {
    match cell {
        Cell::Null => Value::Null,
        Cell::Bool(value) => Value::Bool(*value),
        Cell::Int(value) => Value::from(*value),
        Cell::Float(value) => {
            if value.is_nan() {
                Value::String("nan".to_string())
            } else if value.is_infinite() {
                Value::String(if *value > 0.0 { "inf" } else { "-inf" }.to_string())
            } else {
                serde_json::Number::from_f64(*value)
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            }
        }
        Cell::Text(text) => Value::String(truncate(text, max_chars)),
        Cell::Bytes(data) => {
            let kept = data.len().min(max_chars / 2);
            let mut text = format!("\\x{}", crate::db::util::hex(&data[..kept]));
            if data.len() > max_chars / 2 {
                text.push('…');
            }
            Value::String(text)
        }
        Cell::Json(value) => json_value_json(value, max_chars),
        Cell::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| json_value(item, max_chars))
                .collect(),
        ),
    }
}

fn json_value_json(value: &Value, max_chars: usize) -> Value {
    match value {
        Value::String(text) => Value::String(truncate(text, max_chars)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| json_value_json(item, max_chars))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), json_value_json(item, max_chars)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

pub(super) fn is_falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
    }
}
