//! Allowance and account-activity document cloning for overview rows.

use serde_json::{Map, Value};

pub(super) fn clone_allowance(raw: Option<&Value>) -> Value {
    let mut object = Map::new();
    let source = raw.and_then(Value::as_object);
    object.insert(
        "state".into(),
        source
            .and_then(|map| map.get("state"))
            .cloned()
            .unwrap_or_else(|| Value::String("unknown".to_string())),
    );
    object.insert(
        "reason".into(),
        source
            .and_then(|map| map.get("reason"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    object.insert(
        "ordinary_usage_allowed".into(),
        source
            .and_then(|map| map.get("ordinary_usage_allowed"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    let buckets = match source.and_then(|map| map.get("buckets")) {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    object.insert("buckets".into(), Value::Array(buckets));
    Value::Object(object)
}

pub(super) fn clone_activity(raw: Option<&Value>) -> Value {
    let mut object = Map::new();
    let source = raw.and_then(Value::as_object);
    object.insert(
        "state".into(),
        source
            .and_then(|map| map.get("state"))
            .cloned()
            .unwrap_or_else(|| Value::String("unknown".to_string())),
    );
    object.insert(
        "lifetime_tokens".into(),
        source
            .and_then(|map| map.get("lifetime_tokens"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    let daily = match source.and_then(|map| map.get("daily")) {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    object.insert("daily".into(), Value::Array(daily));
    Value::Object(object)
}
