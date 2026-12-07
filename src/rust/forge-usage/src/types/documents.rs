//! Allowance, account-activity and job-rollup document validators.

use serde_json::Value;

use super::core::{invalid, UsageResult, MAX_BUCKETS, MAX_DAILY};
use super::scalar::{boolean, counter, enum_str, exact, int_in_range, is_int, text, timestamp};

pub fn allowance(value: &Value) -> UsageResult<()> {
    let object = exact(
        value,
        &["state", "reason", "ordinary_usage_allowed", "buckets"],
    )?;
    enum_str(
        &object["state"],
        &[
            "available",
            "unsupported",
            "unknown",
            "auth_required",
            "unavailable",
        ],
    )?;
    if !object["reason"].is_null() {
        text(&object["reason"], 128, false)?;
    }
    if !object["ordinary_usage_allowed"].is_null() {
        boolean(&object["ordinary_usage_allowed"])?;
    }
    let Some(buckets) = object["buckets"].as_array() else {
        return invalid("invalid usage buckets");
    };
    if buckets.len() > MAX_BUCKETS {
        return invalid("invalid usage buckets");
    }
    let mut keys = std::collections::HashSet::new();
    for bucket in buckets {
        let bucket = exact(
            bucket,
            &[
                "key",
                "label",
                "used_percent",
                "window_minutes",
                "resets_at",
            ],
        )?;
        let key = text(&bucket["key"], 128, false)?;
        if !keys.insert(key) {
            return invalid("duplicate usage bucket");
        }
        text(&bucket["label"], 128, false)?;
        let used = &bucket["used_percent"];
        if !used.is_null() {
            let valid = match used.as_f64() {
                Some(number) => (is_int(used) || used.is_f64()) && (0.0..=100.0).contains(&number),
                None => false,
            };
            if !valid {
                return invalid("invalid usage percentage");
            }
        }
        let minutes = &bucket["window_minutes"];
        if !minutes.is_null() && !(is_int(minutes) && int_in_range(minutes, 1, (1i64 << 53) - 1)) {
            return invalid("invalid usage window");
        }
        timestamp(&bucket["resets_at"], true)?;
    }
    Ok(())
}

pub fn account_activity(value: &Value) -> UsageResult<()> {
    let object = exact(value, &["state", "lifetime_tokens", "daily"])?;
    enum_str(&object["state"], &["available", "unknown", "unavailable"])?;
    counter(&object["lifetime_tokens"], false)?;
    let Some(daily) = object["daily"].as_array() else {
        return invalid("invalid usage daily buckets");
    };
    if daily.len() > MAX_DAILY {
        return invalid("invalid usage daily buckets");
    }
    let mut days: Vec<String> = Vec::new();
    for row in daily {
        let row = exact(row, &["day", "tokens"])?;
        let valid_day = row["day"].as_str().is_some_and(super::scalar::is_valid_day);
        let tokens = counter(&row["tokens"], false)?;
        if !valid_day || tokens.is_none() {
            return invalid("invalid usage daily bucket");
        }
        days.push(row["day"].as_str().unwrap_or_default().to_string());
    }
    let mut sorted = days.clone();
    sorted.sort();
    sorted.dedup();
    if days != sorted {
        return invalid("unordered usage daily buckets");
    }
    Ok(())
}

pub fn jobs(value: &Value) -> UsageResult<()> {
    let object = exact(
        value,
        &[
            "scope",
            "input_tokens",
            "output_tokens",
            "cached_input_tokens",
            "total_tokens",
            "known_attempts",
            "unknown_attempts",
            "elapsed_ms",
        ],
    )?;
    enum_str(&object["scope"], &["forge_project"])?;
    for field in [
        "input_tokens",
        "output_tokens",
        "cached_input_tokens",
        "total_tokens",
        "elapsed_ms",
    ] {
        counter(&object[field], false)?;
    }
    for field in ["known_attempts", "unknown_attempts"] {
        let count = &object[field];
        if !(is_int(count) && int_in_range(count, 0, (1i64 << 32) - 1)) {
            return invalid("invalid usage attempt count");
        }
    }
    Ok(())
}
