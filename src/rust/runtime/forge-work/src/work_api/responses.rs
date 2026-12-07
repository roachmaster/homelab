use serde_json::{json, Map, Value};

use crate::work_error::WorkError;

use super::*;

pub(super) fn envelope(kind: &str, correlation: &str, fields: Value) -> Value {
    let mut event = Map::new();
    event.insert("kind".to_string(), json!(kind));
    event.insert("request_id".to_string(), json!(correlation));
    if let Value::Object(extra) = fields {
        for (key, value) in extra {
            event.insert(key, value);
        }
    }
    json!({"protocol_version": 1, "event": event})
}

/// work_api.failed: maps a WorkError to the wire failure body.
/// Reasons ride the "code:reason" encoding (work_config) and are
/// republished only for the bounded submit reason sets.
pub fn failed(correlation: Option<&str>, error: &WorkError) -> (u16, Value) {
    let (status, raw_code) = match error {
        WorkError::Rejected { status, code } => (*status, code.as_str()),
        WorkError::NotFound { .. } => (404, "not_found"),
        WorkError::Store { .. } => (503, "unavailable"),
    };
    let Some(correlation) = correlation else {
        return (status, json!({"error": "invalid_request"}));
    };
    let (base_code, reason) = match raw_code.split_once(':') {
        Some((base, reason)) => (base, Some(reason)),
        None => (raw_code, None),
    };
    let code = if matches!(status, 400 | 413 | 415) {
        "invalid_request"
    } else if matches!(status, 401 | 403) {
        "denied"
    } else if status == 404 {
        "not_found"
    } else if status == 409 && CONFLICT_CODES.contains(&base_code) {
        base_code
    } else if status == 503 && base_code == "queue_full" {
        "queue_full"
    } else {
        "unavailable"
    };
    let out_status = if code == "unavailable" { 503 } else { status };
    let reason = reason.filter(|reason| {
        (code == "result_mismatch" && SUBMIT_MISMATCH_REASONS.contains(reason))
            || (code == "denied" && SUBMIT_DENIED_REASONS.contains(reason))
            || (code == "invalid_request" && crate::defect::FAILURE_REASONS.contains(reason))
    });
    let mut fields = Map::new();
    fields.insert("code".to_string(), json!(code));
    if let Some(reason) = reason {
        fields.insert("reason".to_string(), json!(reason));
    }
    (
        out_status,
        envelope("work_failed", correlation, Value::Object(fields)),
    )
}

// ---------------------------------------------------------------------
// Extension response wrappers (work_api.py)
// ---------------------------------------------------------------------

pub(super) fn strip_key(value: &mut Value, key: &str) {
    fn walk(value: &mut Value, key: &str) {
        match value {
            Value::Object(map) => {
                map.remove(key);
                for child in map.values_mut() {
                    walk(child, key);
                }
            }
            Value::Array(items) => {
                for child in items {
                    walk(child, key);
                }
            }
            _ => {}
        }
    }
    walk(value, key);
}

pub(super) fn event_mut(body: &mut Value) -> Option<&mut Map<String, Value>> {
    body.get_mut("event")?.as_object_mut()
}

/// Strips the delivery projections unless version 1 negotiated.
pub fn delivery_response(response: (u16, Value), version: Option<i64>) -> (u16, Value) {
    if version == Some(1) {
        return response;
    }
    let (status, mut body) = response;
    let kind = body
        .get("event")
        .and_then(|event| event.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(event) = event_mut(&mut body) {
        match kind.as_str() {
            "work_catalog" => {
                if let Some(projects) = event.get_mut("projects").and_then(Value::as_array_mut) {
                    for project in projects {
                        if let Some(map) = project.as_object_mut() {
                            map.remove("delivery");
                        }
                    }
                }
            }
            "work_opened" => {
                if let Some(task) = event.get_mut("task").and_then(Value::as_object_mut) {
                    task.remove("delivery");
                }
            }
            "work_listed" => {
                if let Some(tasks) = event.get_mut("tasks").and_then(Value::as_array_mut) {
                    for task in tasks {
                        if let Some(map) = task.as_object_mut() {
                            map.remove("delivery");
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (status, body)
}

/// Strips every retry_event key unless version 1 negotiated.
pub fn retry_events_response(response: (u16, Value), version: Option<i64>) -> (u16, Value) {
    if version == Some(1) {
        return response;
    }
    let (status, mut body) = response;
    if let Some(event) = body.get_mut("event") {
        strip_key(event, "retry_event");
    }
    (status, body)
}

/// Keep pre-ABI19 browser tabs compatible with full internal task projections.
pub fn defect_metadata_response(mut response: (u16, Value), version: Option<i64>) -> (u16, Value) {
    if version == Some(1) {
        return response;
    }
    fn legacy(task: &mut Value) {
        if let Some(obj) = task.as_object_mut() {
            for key in ["task_kind", "defect", "filed_defects"] {
                obj.remove(key);
            }
        }
    }
    if let Some(event) = response.1.get_mut("event").and_then(Value::as_object_mut) {
        match event.get("kind").and_then(Value::as_str) {
            Some("work_opened") => {
                if let Some(task) = event.get_mut("task") {
                    legacy(task);
                }
            }
            Some("work_listed") => {
                if let Some(tasks) = event.get_mut("tasks").and_then(Value::as_array_mut) {
                    tasks.iter_mut().for_each(legacy);
                }
            }
            Some("work_failed")
                if event
                    .get("reason")
                    .and_then(Value::as_str)
                    .is_some_and(|reason| reason.starts_with("defect.")) =>
            {
                event.remove("reason");
            }
            _ => {}
        }
    }
    response
}

/// Strips per-event attribution unless version 1 negotiated.
pub fn event_attribution_response(response: (u16, Value), version: Option<i64>) -> (u16, Value) {
    if version == Some(1) {
        return response;
    }
    let (status, mut body) = response;
    let is_events = body
        .get("event")
        .and_then(|event| event.get("kind"))
        .and_then(Value::as_str)
        == Some("work_events");
    if is_events {
        if let Some(events) = body
            .get_mut("event")
            .and_then(|event| event.get_mut("events"))
            .and_then(Value::as_array_mut)
        {
            for item in events {
                if let Some(map) = item.as_object_mut() {
                    map.remove("attribution");
                }
            }
        }
    }
    (status, body)
}

// ---------------------------------------------------------------------
// Decode (work_api.py decode + validators)
// ---------------------------------------------------------------------
