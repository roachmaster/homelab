//! Bounded scalar and field validators for usage DTOs.

use serde_json::{Map, Value};

use super::core::{invalid, UsageResult, MAX_COUNTER_DIGITS};

pub fn is_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub fn is_uuid36(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)
            }
        })
}

pub fn is_counter_str(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_COUNTER_DIGITS
        && bytes.iter().all(|b| b.is_ascii_digit())
        && (bytes.len() == 1 || bytes[0] != b'0')
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Strict YYYY-MM-DD with a real calendar date (the fromisoformat +
/// isoformat round-trip equality in the Python validator).
pub fn is_valid_day(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = &value[range];
        if slice.bytes().all(|b| b.is_ascii_digit()) {
            slice.parse().ok()
        } else {
            None
        }
    };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)
}

/// The TIMESTAMP shape: ISO seconds with optional fraction and a UTC
/// suffix (Z or +00:00), denoting a real calendar instant.
pub fn is_valid_timestamp(value: &str) -> bool {
    if value.len() > 80 {
        return false;
    }
    let (body, suffix_len) = if let Some(stripped) = value.strip_suffix('Z') {
        (stripped, 1)
    } else if let Some(stripped) = value.strip_suffix("+00:00") {
        (stripped, 6)
    } else {
        return false;
    };
    let _ = suffix_len;
    let bytes = body.as_bytes();
    if bytes.len() < 19 || bytes[10] != b'T' || bytes[13] != b':' || bytes[16] != b':' {
        return false;
    }
    if !is_valid_day(&body[..10]) {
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
    if hour > 23 || minute > 59 || second > 59 {
        return false;
    }
    if bytes.len() == 19 {
        return true;
    }
    // Optional fraction: '.' followed by one or more digits, nothing else.
    bytes[19] == b'.' && bytes.len() > 20 && bytes[20..].iter().all(|b| b.is_ascii_digit())
}

pub fn text(value: &Value, maximum: usize, empty: bool) -> UsageResult<String> {
    let Some(value) = value.as_str() else {
        return invalid("invalid usage text");
    };
    if (!empty && value.trim().is_empty())
        || value.len() > maximum
        || value
            .chars()
            .any(|c| (c as u32) < 32 || (127..=159).contains(&(c as u32)))
    {
        return invalid("invalid usage text");
    }
    Ok(value.to_string())
}

pub fn identifier(value: &Value) -> UsageResult<String> {
    match value.as_str() {
        Some(value) if is_name(value) => Ok(value.to_string()),
        _ => invalid("invalid usage identifier"),
    }
}

/// A canonical decimal counter; JSON null stays null. With
/// `provider_integer`, a non-negative JSON integer is converted.
pub fn counter(value: &Value, provider_integer: bool) -> UsageResult<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    if provider_integer {
        if let Some(integer) = value.as_i64() {
            if integer >= 0 {
                return Ok(Some(integer.to_string()));
            }
            return invalid("invalid usage counter");
        }
        if let Some(integer) = value.as_u64() {
            return Ok(Some(integer.to_string()));
        }
    }
    match value.as_str() {
        Some(value) if is_counter_str(value) => Ok(Some(value.to_string())),
        _ => invalid("invalid usage counter"),
    }
}

pub fn timestamp(value: &Value, nullable: bool) -> UsageResult<Option<String>> {
    if value.is_null() {
        return if nullable {
            Ok(None)
        } else {
            invalid("invalid usage timestamp")
        };
    }
    match value.as_str() {
        Some(value) if is_valid_timestamp(value) => Ok(Some(value.to_string())),
        _ => invalid("invalid usage timestamp"),
    }
}

pub fn exact<'a>(value: &'a Value, fields: &[&str]) -> UsageResult<&'a Map<String, Value>> {
    let Some(object) = value.as_object() else {
        return invalid("invalid usage fields");
    };
    if object.len() != fields.len() || !fields.iter().all(|field| object.contains_key(*field)) {
        return invalid("invalid usage fields");
    }
    Ok(object)
}

pub fn enum_str(value: &Value, values: &[&str]) -> UsageResult<String> {
    match value.as_str() {
        Some(value) if values.contains(&value) => Ok(value.to_string()),
        _ => invalid("invalid usage state"),
    }
}

pub fn boolean(value: &Value) -> UsageResult<bool> {
    match value.as_bool() {
        Some(value) => Ok(value),
        None => invalid("invalid usage boolean"),
    }
}

pub(super) fn is_int(value: &Value) -> bool {
    value.is_i64() || value.is_u64()
}

pub fn int_in_range(value: &Value, low: i64, high: i64) -> bool {
    if let Some(integer) = value.as_i64() {
        return (low..=high).contains(&integer);
    }
    if let Some(integer) = value.as_u64() {
        return integer >= low as u64 && integer <= high as u64;
    }
    false
}

