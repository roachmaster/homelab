//! Collector snapshot document validation (attempt usage and provider snapshots).

use serde_json::{Map, Value};

use super::validation::{
    validate_bounded_text, validate_decimal_counter, validate_safe_error_code,
    validate_utc_rfc3339,
};
use crate::types::{is_counter_str, is_name, is_valid_day};

const ATTEMPT_USAGE_KEYS: &[&str] = &[
    "input_tokens",
    "output_tokens",
    "cached_input_tokens",
    "total_tokens",
    "source",
    "coverage",
    "session_provenance",
];

/// Strictly validate normalized 7-key attempt usage JSON before
/// persistence; returns the sanitized document.
pub fn validate_attempt_usage(usage: &Value) -> Result<Value, String> {
    let Some(object) = usage.as_object() else {
        return Err("Attempt usage must contain exact 7 contract keys".to_string());
    };
    if object.len() != ATTEMPT_USAGE_KEYS.len()
        || !ATTEMPT_USAGE_KEYS
            .iter()
            .all(|key| object.contains_key(*key))
    {
        return Err("Attempt usage must contain exact 7 contract keys".to_string());
    }
    let mut sanitized = Map::new();
    for key in [
        "input_tokens",
        "output_tokens",
        "cached_input_tokens",
        "total_tokens",
    ] {
        let counter = validate_decimal_counter(&object[key], key)?;
        sanitized.insert(key.into(), counter.map_or(Value::Null, Value::String));
    }
    for (key, valid, message) in [
        (
            "source",
            [
                "codex-exec-turn-v1",
                "agy-result-v1",
                "grok-headless-end-v1",
                "muse-run-usage-v1",
            ]
            .as_slice(),
            "Invalid attempt usage source",
        ),
        (
            "coverage",
            ["complete", "partial", "unknown"].as_slice(),
            "Invalid attempt usage coverage",
        ),
        (
            "session_provenance",
            ["fresh_session", "unverified_baseline"].as_slice(),
            "Invalid attempt usage session_provenance",
        ),
    ] {
        let value = object[key].as_str().unwrap_or_default();
        if !valid.contains(&value) {
            return Err(message.to_string());
        }
        sanitized.insert(key.into(), Value::String(value.to_string()));
    }
    Ok(Value::Object(sanitized))
}

/// Strictly validate the exact 8-key collector provider usage
/// snapshot; returns the sanitized rebuild.
pub fn validate_provider_snapshot(snapshot: &Value) -> Result<Value, String> {
    let Some(object) = snapshot.as_object() else {
        return Err("Provider usage snapshot must contain exact 8 contract keys".to_string());
    };
    let keys = [
        "snapshot_state",
        "observed_at",
        "source",
        "version",
        "last_error",
        "allowance",
        "account_activity",
        "account_identity",
    ];
    if object.len() != keys.len() || !keys.iter().all(|key| object.contains_key(*key)) {
        return Err("Provider usage snapshot must contain exact 8 contract keys".to_string());
    }
    let snapshot_state = object["snapshot_state"].as_str().unwrap_or_default();
    if !["fresh", "stale", "unknown", "unavailable", "auth_required"].contains(&snapshot_state) {
        return Err("Invalid snapshot_state".to_string());
    }
    let observed_at = if object["observed_at"].is_null() {
        None
    } else {
        Some(validate_utc_rfc3339(
            object["observed_at"].as_str().unwrap_or_default(),
            "observed_at",
        )?)
    };
    let source = validate_bounded_text(&object["source"], 128, "source")?;
    let version = validate_bounded_text(&object["version"], 64, "version")?;
    let last_error = if object["last_error"].is_null() {
        None
    } else {
        Some(validate_safe_error_code(&object["last_error"])?)
    };
    let account_identity = if object["account_identity"].is_null() {
        None
    } else {
        let identity = object["account_identity"].as_str().unwrap_or_default();
        let valid = identity.len() == 64
            && identity
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !valid {
            return Err("account_identity must be null or 64-char lower hex HMAC".to_string());
        }
        Some(identity.to_string())
    };
    let raw_allowance = object["allowance"]
        .as_object()
        .ok_or_else(|| "Invalid allowance object".to_string())?;
    if raw_allowance.len() != 4
        || !["state", "reason", "ordinary_usage_allowed", "buckets"]
            .iter()
            .all(|key| raw_allowance.contains_key(*key))
    {
        return Err("Invalid allowance object".to_string());
    }
    let a_state = raw_allowance["state"].as_str().unwrap_or_default();
    if ![
        "available",
        "unsupported",
        "unknown",
        "auth_required",
        "unavailable",
    ]
    .contains(&a_state)
    {
        return Err("Invalid allowance.state".to_string());
    }
    let a_reason = if raw_allowance["reason"].is_null() {
        None
    } else {
        Some(validate_bounded_text(
            &raw_allowance["reason"],
            128,
            "allowance.reason",
        )?)
    };
    let ordinary = &raw_allowance["ordinary_usage_allowed"];
    if !ordinary.is_null() && !ordinary.is_boolean() {
        return Err("Invalid allowance.ordinary_usage_allowed".to_string());
    }
    let raw_buckets = raw_allowance["buckets"]
        .as_array()
        .ok_or_else(|| "Invalid allowance.buckets".to_string())?;
    if raw_buckets.len() > crate::types::MAX_BUCKETS {
        return Err("Invalid allowance.buckets".to_string());
    }
    let mut buckets = Vec::new();
    for bucket in raw_buckets {
        let bucket = bucket
            .as_object()
            .ok_or_else(|| "Invalid allowance bucket entry".to_string())?;
        if bucket.len() != 5
            || ![
                "key",
                "label",
                "used_percent",
                "window_minutes",
                "resets_at",
            ]
            .iter()
            .all(|key| bucket.contains_key(*key))
        {
            return Err("Invalid allowance bucket entry".to_string());
        }
        let b_key = bucket["key"].as_str().unwrap_or_default();
        if !is_name(b_key) {
            return Err("Invalid bucket key".to_string());
        }
        let b_label = validate_bounded_text(&bucket["label"], 128, "bucket label")?;
        let used_pct = &bucket["used_percent"];
        if !used_pct.is_null() {
            let valid = match used_pct.as_f64() {
                Some(number) => (0.0..=100.0).contains(&number),
                None => false,
            };
            if !valid {
                return Err("Invalid bucket used_percent".to_string());
            }
        }
        let win_min = &bucket["window_minutes"];
        if !win_min.is_null() && !crate::types::int_in_range(win_min, 1, (1i64 << 53) - 1) {
            return Err("Invalid bucket window_minutes".to_string());
        }
        let resets_at = if bucket["resets_at"].is_null() {
            None
        } else {
            Some(validate_utc_rfc3339(
                bucket["resets_at"].as_str().unwrap_or_default(),
                "resets_at",
            )?)
        };
        let mut entry = Map::new();
        entry.insert("key".into(), Value::String(b_key.to_string()));
        entry.insert("label".into(), Value::String(b_label));
        entry.insert("used_percent".into(), used_pct.clone());
        entry.insert("window_minutes".into(), win_min.clone());
        entry.insert(
            "resets_at".into(),
            resets_at.map_or(Value::Null, Value::String),
        );
        buckets.push(Value::Object(entry));
    }
    let raw_activity = object["account_activity"]
        .as_object()
        .ok_or_else(|| "Invalid account_activity object".to_string())?;
    if raw_activity.len() != 3
        || !["state", "lifetime_tokens", "daily"]
            .iter()
            .all(|key| raw_activity.contains_key(*key))
    {
        return Err("Invalid account_activity object".to_string());
    }
    let act_state = raw_activity["state"].as_str().unwrap_or_default();
    if !["available", "unknown", "unavailable"].contains(&act_state) {
        return Err("Invalid account_activity.state".to_string());
    }
    let lifetime = validate_decimal_counter(&raw_activity["lifetime_tokens"], "lifetime_tokens")?;
    let raw_daily = raw_activity["daily"]
        .as_array()
        .ok_or_else(|| "Invalid account_activity.daily".to_string())?;
    if raw_daily.len() > crate::types::MAX_DAILY {
        return Err("Invalid account_activity.daily".to_string());
    }
    let mut daily = Vec::new();
    for entry in raw_daily {
        let entry = entry
            .as_object()
            .ok_or_else(|| "Invalid account_activity.daily entry".to_string())?;
        if entry.len() != 2 || !entry.contains_key("day") || !entry.contains_key("tokens") {
            return Err("Invalid account_activity.daily entry".to_string());
        }
        let day = entry["day"].as_str().unwrap_or_default();
        if !is_valid_day(day) {
            return Err("Invalid daily day format".to_string());
        }
        let tokens = entry["tokens"].as_str().unwrap_or_default();
        if !is_counter_str(tokens) {
            return Err("Invalid daily tokens decimal string".to_string());
        }
        let mut row = Map::new();
        row.insert("day".into(), Value::String(day.to_string()));
        row.insert("tokens".into(), Value::String(tokens.to_string()));
        daily.push(Value::Object(row));
    }
    let mut allowance = Map::new();
    allowance.insert("state".into(), Value::String(a_state.to_string()));
    allowance.insert("reason".into(), a_reason.map_or(Value::Null, Value::String));
    allowance.insert("ordinary_usage_allowed".into(), ordinary.clone());
    allowance.insert("buckets".into(), Value::Array(buckets));
    let mut activity = Map::new();
    activity.insert("state".into(), Value::String(act_state.to_string()));
    activity.insert(
        "lifetime_tokens".into(),
        lifetime.map_or(Value::Null, Value::String),
    );
    activity.insert("daily".into(), Value::Array(daily));
    let mut result = Map::new();
    result.insert(
        "snapshot_state".into(),
        Value::String(snapshot_state.to_string()),
    );
    result.insert(
        "observed_at".into(),
        observed_at.map_or(Value::Null, Value::String),
    );
    result.insert("source".into(), Value::String(source));
    result.insert("version".into(), Value::String(version));
    result.insert(
        "last_error".into(),
        last_error.map_or(Value::Null, Value::String),
    );
    result.insert("allowance".into(), Value::Object(allowance));
    result.insert("account_activity".into(), Value::Object(activity));
    result.insert(
        "account_identity".into(),
        account_identity.map_or(Value::Null, Value::String),
    );
    Ok(Value::Object(result))
}
