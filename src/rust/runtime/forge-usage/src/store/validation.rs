//! Store validation primitives: UTC, counter, text and error-code checks.

use serde_json::Value;

use crate::types::is_counter_str;

/// Strict UTC RFC3339 with a Z suffix and at most 6 fraction digits.
pub fn is_valid_utc_rfc3339(value: &str) -> bool {
    let Some(body) = value.strip_suffix('Z') else {
        return false;
    };
    let bytes = body.as_bytes();
    if bytes.len() < 19 || bytes[10] != b'T' {
        return false;
    }
    if !crate::types::is_valid_day(&body[..10]) {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = &body[range];
        if slice.bytes().all(|b| b.is_ascii_digit()) {
            slice.parse().ok()
        } else {
            None
        }
    };
    let (Some(hour), Some(minute), Some(second)) = (digits(11..13), digits(14..16), digits(17..19))
    else {
        return false;
    };
    if hour > 23 || minute > 59 || second > 59 || bytes[13] != b':' || bytes[16] != b':' {
        return false;
    }
    if bytes.len() == 19 {
        return true;
    }
    bytes[19] == b'.'
        && (21..=26).contains(&bytes.len())
        && bytes[20..].iter().all(|b| b.is_ascii_digit())
}

pub fn validate_utc_rfc3339(value: &str, label: &str) -> Result<String, String> {
    if is_valid_utc_rfc3339(value) {
        Ok(value.to_string())
    } else {
        Err(format!("Invalid UTC RFC3339 {label}"))
    }
}

pub fn validate_decimal_counter(value: &Value, label: &str) -> Result<Option<String>, String> {
    if value.is_null() {
        return Ok(None);
    }
    match value.as_str() {
        Some(value) if is_counter_str(value) => Ok(Some(value.to_string())),
        _ => Err(format!("Invalid canonical decimal string for {label}")),
    }
}

pub fn validate_bounded_text(
    value: &Value,
    max_bytes: usize,
    label: &str,
) -> Result<String, String> {
    let Some(value) = value.as_str() else {
        return Err(format!("Invalid {label}"));
    };
    if value.trim().is_empty() || value.len() > max_bytes || value.chars().any(|c| c.is_control()) {
        return Err(format!("Invalid {label}"));
    }
    Ok(value.to_string())
}

pub fn validate_safe_error_code(value: &Value) -> Result<String, String> {
    let valid = value.as_str().is_some_and(|value| {
        !value.is_empty()
            && value.len() <= 64
            && value.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
            })
    });
    if valid {
        Ok(value.as_str().unwrap_or_default().to_string())
    } else {
        Err("Invalid safe error code".to_string())
    }
}
