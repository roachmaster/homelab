//! Codex quota window and account activity parsing.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::rpc::ProviderFailure;
use crate::types::{
    account_activity, allowance, boolean, counter, text, InvalidUsage, UsageResult, MAX_BUCKETS,
    MAX_DAILY,
};

use super::clock::iso_from_epoch;

pub(super) fn reset_time(value: &Value) -> UsageResult<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    let valid =
        (value.is_i64() || value.is_u64()) && crate::types::int_in_range(value, 0, 253_402_300_799);
    if !valid {
        return Err(InvalidUsage("invalid quota reset"));
    }
    let epoch = value.as_i64().unwrap_or(0);
    Ok(Some(iso_from_epoch(epoch)))
}

pub(super) fn quota_windows(raw: &Value) -> Result<Value, ProviderFailure> {
    let invalid = |_: InvalidUsage| ProviderFailure::new("malformed_metadata");
    let object = raw
        .as_object()
        .ok_or_else(|| ProviderFailure::new("malformed_metadata"))?;
    let ordinary = object
        .get("ordinaryUsageAllowed")
        .cloned()
        .unwrap_or(Value::Null);
    if !ordinary.is_null() {
        boolean(&ordinary).map_err(invalid)?;
    }
    let by_id = object
        .get("rateLimitsByLimitId")
        .cloned()
        .unwrap_or(Value::Null);
    if !by_id.is_null() && !by_id.is_object() {
        return Err(ProviderFailure::new("malformed_metadata"));
    }
    let mut meters: Vec<(String, Value)> = Vec::new();
    if let Some(by_id) = by_id.as_object().filter(|map| !map.is_empty()) {
        for key in by_id.keys() {
            text(&Value::String(key.clone()), 96, false).map_err(invalid)?;
        }
        let mut items: Vec<(&String, &Value)> = by_id.iter().collect();
        items.sort_by(|left, right| left.0.cmp(right.0));
        for (key, meter) in items {
            meters.push((key.clone(), meter.clone()));
        }
    } else {
        let single = object
            .get("rateLimits")
            .filter(|value| value.is_object())
            .ok_or_else(|| ProviderFailure::new("malformed_metadata"))?;
        let key = match single.get("limitId") {
            None | Some(Value::Null) => "legacy".to_string(),
            Some(Value::String(value)) if value.is_empty() => "legacy".to_string(),
            Some(Value::String(value)) => value.clone(),
            // A non-string limitId fails the text(key) check below, as
            // in Python.
            Some(other) => {
                text(other, 96, false).map_err(invalid)?;
                unreachable!("non-string limitId passed text validation")
            }
        };
        meters.push((key, single.clone()));
    }
    if meters.len() > MAX_BUCKETS {
        return Err(ProviderFailure::new("response_limit"));
    }
    let mut buckets = Vec::new();
    for (key, meter) in &meters {
        text(&Value::String(key.clone()), 96, false).map_err(invalid)?;
        let meter_object = meter
            .as_object()
            .ok_or_else(|| ProviderFailure::new("malformed_metadata"))?;
        match meter_object.get("limitId") {
            None | Some(Value::Null) => {}
            Some(Value::String(value)) if value == key => {}
            _ => return Err(ProviderFailure::new("malformed_metadata")),
        }
        let label_raw = match meter_object.get("limitName") {
            None | Some(Value::Null) => Value::String(key.clone()),
            Some(Value::String(value)) if value.is_empty() => Value::String(key.clone()),
            Some(other) => other.clone(),
        };
        let label = text(&label_raw, 96, false).map_err(invalid)?;
        for name in ["primary", "secondary"] {
            let window = meter_object.get(name).cloned().unwrap_or(Value::Null);
            if window.is_null() {
                continue;
            }
            let window = window
                .as_object()
                .ok_or_else(|| ProviderFailure::new("malformed_metadata"))?;
            let capitalized = match name {
                "primary" => "Primary",
                _ => "Secondary",
            };
            let mut bucket = Map::new();
            bucket.insert("key".into(), Value::String(format!("{key}.{name}")));
            bucket.insert(
                "label".into(),
                Value::String(format!("{label} · {capitalized}")),
            );
            bucket.insert(
                "used_percent".into(),
                window.get("usedPercent").cloned().unwrap_or(Value::Null),
            );
            bucket.insert(
                "window_minutes".into(),
                window
                    .get("windowDurationMins")
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            let resets = reset_time(&window.get("resetsAt").cloned().unwrap_or(Value::Null))
                .map_err(invalid)?;
            bucket.insert(
                "resets_at".into(),
                resets.map_or(Value::Null, Value::String),
            );
            buckets.push(Value::Object(bucket));
        }
    }
    if buckets.len() > MAX_BUCKETS {
        return Err(ProviderFailure::new("response_limit"));
    }
    let mut result = Map::new();
    result.insert(
        "state".into(),
        Value::String(
            if buckets.is_empty() {
                "unknown"
            } else {
                "available"
            }
            .to_string(),
        ),
    );
    result.insert(
        "reason".into(),
        if buckets.is_empty() {
            Value::String("no_windows".to_string())
        } else {
            Value::Null
        },
    );
    result.insert("ordinary_usage_allowed".into(), ordinary);
    result.insert("buckets".into(), Value::Array(buckets));
    let value = Value::Object(result);
    allowance(&value).map_err(invalid)?;
    Ok(value)
}

pub(super) fn activity_value(raw: Option<&Value>) -> UsageResult<Value> {
    let Some(raw) = raw else {
        return Ok(super::snapshot::unknown_activity("unavailable"));
    };
    let object = raw
        .as_object()
        .ok_or(InvalidUsage("invalid account activity"))?;
    let summary = object
        .get("summary")
        .filter(|value| value.is_object())
        .ok_or(InvalidUsage("invalid account activity"))?;
    let lifetime = counter(&summary["lifetimeTokens"], true)?;
    let daily_raw = object
        .get("dailyUsageBuckets")
        .cloned()
        .unwrap_or(Value::Null);
    if !daily_raw.is_null() {
        match daily_raw.as_array() {
            Some(rows) if rows.len() <= 4096 => {}
            _ => return Err(InvalidUsage("invalid account activity buckets")),
        }
    }
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(daily) = daily_raw.as_array() {
        for item in daily {
            let item = item
                .as_object()
                .ok_or(InvalidUsage("invalid account activity bucket"))?;
            let day = item.get("startDate").cloned().unwrap_or(Value::Null);
            let valid_day = day.as_str().is_some_and(crate::types::is_valid_day);
            let tokens = counter(item.get("tokens").unwrap_or(&Value::Null), true)?;
            let day_text = day.as_str().unwrap_or_default().to_string();
            if !valid_day || !seen.insert(day_text.clone()) || tokens.is_none() {
                return Err(InvalidUsage("invalid account activity bucket"));
            }
            rows.push((day_text, tokens.unwrap()));
        }
    }
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let daily: Vec<Value> = rows
        .iter()
        .skip(rows.len().saturating_sub(MAX_DAILY))
        .map(|(day, tokens)| {
            let mut row = Map::new();
            row.insert("day".into(), Value::String(day.clone()));
            row.insert("tokens".into(), Value::String(tokens.clone()));
            Value::Object(row)
        })
        .collect();
    let mut result = Map::new();
    result.insert(
        "state".into(),
        Value::String(
            if lifetime.is_some() || !daily_raw.is_null() {
                "available"
            } else {
                "unknown"
            }
            .to_string(),
        ),
    );
    result.insert(
        "lifetime_tokens".into(),
        lifetime.map_or(Value::Null, Value::String),
    );
    result.insert("daily".into(), Value::Array(daily));
    let value = Value::Object(result);
    account_activity(&value)?;
    Ok(value)
}

/// HMAC-SHA256 (hand-rolled over sha2, as in forge-ci-common).
pub(super) fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let inner: Vec<u8> = key_block.iter().map(|byte| byte ^ 0x36).collect();
    let outer: Vec<u8> = key_block.iter().map(|byte| byte ^ 0x5c).collect();
    let mut hasher = Sha256::new();
    hasher.update(&inner);
    hasher.update(message);
    let inner_digest = hasher.finalize();
    let mut hasher = Sha256::new();
    hasher.update(&outer);
    hasher.update(inner_digest);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
