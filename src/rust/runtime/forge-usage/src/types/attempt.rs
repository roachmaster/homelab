//! Canonical attempt accounting: decimal counters and normalization.

use serde_json::{Map, Value};

use super::core::{invalid, UsageResult, MAX_COUNTER_DIGITS};
use super::scalar::counter;

/// Add two canonical decimal strings (arbitrary precision, as Python).
pub fn add_decimal(left: &str, right: &str) -> String {
    let (a, b) = (left.as_bytes(), right.as_bytes());
    let mut result = Vec::with_capacity(a.len().max(b.len()) + 1);
    let mut carry = 0u8;
    for index in 0..a.len().max(b.len()) {
        let da = if index < a.len() {
            a[a.len() - 1 - index] - b'0'
        } else {
            0
        };
        let db = if index < b.len() {
            b[b.len() - 1 - index] - b'0'
        } else {
            0
        };
        let sum = da + db + carry;
        result.push(b'0' + sum % 10);
        carry = sum / 10;
    }
    if carry > 0 {
        result.push(b'0' + carry);
    }
    result.reverse();
    String::from_utf8(result).unwrap_or_default()
}

/// Sum canonical counters; None when the total exceeds MAX_COUNTER.
pub fn sum_counters(values: &[&str]) -> Option<String> {
    let mut total = "0".to_string();
    for value in values {
        total = add_decimal(&total, value);
    }
    if total.len() > MAX_COUNTER_DIGITS {
        None
    } else {
        Some(total)
    }
}

/// Accept one reported counter or agreeing aliases; null means
/// unreported (any invalid reported value voids the whole lookup).
fn attempt_counter(raw: &Map<String, Value>, fields: &[&str]) -> Option<String> {
    let mut reported: Vec<String> = Vec::new();
    for field in fields {
        if let Some(value) = raw.get(*field) {
            if !value.is_null() {
                match counter(value, true) {
                    Ok(Some(value)) => reported.push(value),
                    _ => return None,
                }
            }
        }
    }
    if !reported.is_empty() && reported.iter().all(|value| *value == reported[0]) {
        Some(reported[0].clone())
    } else {
        None
    }
}

/// Attribute one trusted terminal event, never step records or
/// parent+child sums (normalize_attempt_usage in usage_types.py).
///
/// AGY result usage is accepted only with a verified fresh-session
/// baseline. Resumed processes without that baseline keep counters
/// unknown. Cached-token aliases describe the same metric and must not
/// be summed or added to totals.
pub fn normalize_attempt_usage(
    provider: &str,
    raw_usage: Option<&Value>,
    fresh_session: bool,
) -> UsageResult<Value> {
    if !["antigravity", "codex", "grok", "muse"].contains(&provider) {
        return invalid("invalid usage state");
    }
    let source = match provider {
        "antigravity" => "agy-result-v1",
        "codex" => "codex-exec-turn-v1",
        "grok" => "grok-headless-end-v1",
        _ => "muse-run-usage-v1",
    };
    let raw = raw_usage.and_then(Value::as_object);
    let mut input: Option<String> = None;
    let mut output: Option<String> = None;
    let mut cached: Option<String> = None;
    let mut total: Option<String> = None;
    if fresh_session {
        if let Some(raw) = raw {
            if provider == "grok" {
                // Installed guide: native input is UNCACHED. Forge input
                // is the full prompt.
                let raw_input = attempt_counter(raw, &["input_tokens"]);
                let raw_cache_read = attempt_counter(raw, &["cache_read_input_tokens"]);
                let raw_cache_creation = attempt_counter(raw, &["cache_creation_input_tokens"]);
                let raw_output = attempt_counter(raw, &["output_tokens"]);
                let raw_total = attempt_counter(raw, &["total_tokens"]);
                if let (Some(a), Some(b), Some(c)) =
                    (&raw_input, &raw_cache_read, &raw_cache_creation)
                {
                    input = sum_counters(&[a, b, c]);
                }
                output = raw_output;
                cached = raw_cache_read;
                total = raw_total;
            } else {
                let cache_fields: &[&str] = match provider {
                    "antigravity" => &["cache_read_tokens", "cached_tokens"],
                    "muse" => &["cached_tokens"],
                    _ => &["cached_input_tokens"],
                };
                input = attempt_counter(raw, &["input_tokens"]);
                output = attempt_counter(raw, &["output_tokens"]);
                cached = attempt_counter(raw, cache_fields);
                if provider == "antigravity" {
                    total = attempt_counter(raw, &["total_tokens"]);
                } else if let (Some(input_value), Some(output_value)) = (&input, &output) {
                    // Codex convention; Muse is pinned to --provider meta,
                    // whose cached_tokens are an input subset and whose
                    // total = input + output. This convention must not be
                    // reused for arbitrary Muse providers.
                    total = sum_counters(&[input_value, output_value]);
                }
            }
        }
    }
    let primary = [&input, &output, &total];
    let coverage = if primary.iter().all(|value| value.is_some()) {
        "complete"
    } else if [&input, &output, &cached, &total]
        .iter()
        .any(|value| value.is_some())
    {
        "partial"
    } else {
        "unknown"
    };
    let mut object = Map::new();
    let wrap = |value: &Option<String>| value.clone().map_or(Value::Null, Value::String);
    object.insert("input_tokens".into(), wrap(&input));
    object.insert("output_tokens".into(), wrap(&output));
    object.insert("cached_input_tokens".into(), wrap(&cached));
    object.insert("total_tokens".into(), wrap(&total));
    object.insert("source".into(), Value::String(source.to_string()));
    object.insert("coverage".into(), Value::String(coverage.to_string()));
    object.insert(
        "session_provenance".into(),
        Value::String(
            if fresh_session {
                "fresh_session"
            } else {
                "unverified_baseline"
            }
            .to_string(),
        ),
    );
    Ok(Value::Object(object))
}

