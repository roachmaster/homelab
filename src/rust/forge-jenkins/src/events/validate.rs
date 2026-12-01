use super::types::{MAX_BUILD_URL_BYTES, MAX_ERROR_BYTES};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Canonical JSON bytes (sort_keys, compact separators,
/// ensure_ascii=False, NaN refused by construction).
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    serde_json::to_string(value)
        .unwrap_or_default()
        .into_bytes()
}

pub fn sha256_canonical(value: &Value) -> String {
    format!("{:x}", Sha256::digest(canonical_json_bytes(value)))
}

pub(super) fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

pub fn validate_identifier(value: &str, label: &str) -> Result<String, String> {
    if is_identifier(value) {
        Ok(value.to_string())
    } else {
        Err(format!("Invalid Jenkins {label}"))
    }
}

pub(super) fn is_printable_ascii_128(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

pub fn validate_owner(value: &str) -> Result<String, String> {
    if !value.trim().is_empty() && is_printable_ascii_128(value) {
        Ok(value.to_string())
    } else {
        Err("Invalid Jenkins owner".to_string())
    }
}

/// A producer actor is `kind:id` (fix 2 vocabulary,
/// single-text form).
pub fn validate_actor(value: &str) -> Result<String, String> {
    let valid = value.len() <= 128 && {
        match value.split_once(':') {
            Some((kind, id)) => {
                !kind.is_empty()
                    && kind.bytes().all(|byte| byte.is_ascii_lowercase())
                    && !id.is_empty()
                    && id.len() <= 128
                    && id.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')
                    })
            }
            None => false,
        }
    };
    if valid {
        Ok(value.to_string())
    } else {
        Err("Invalid Jenkins actor".to_string())
    }
}

pub fn validate_job_name(value: &str) -> Result<String, String> {
    let shape = !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'/' | b'-'));
    if !shape {
        return Err("Invalid Jenkins job_name".to_string());
    }
    if value.starts_with('/') || value.ends_with('/') || value.contains("//") {
        return Err("Invalid Jenkins job_name path".to_string());
    }
    if value
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err("Invalid Jenkins job_name segment".to_string());
    }
    Ok(value.to_string())
}

pub(super) fn is_delivery_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-'))
}

pub fn validate_delivery_id(value: &str) -> Result<String, String> {
    if is_delivery_id(value) {
        Ok(value.to_string())
    } else {
        Err("Invalid Jenkins delivery_id".to_string())
    }
}

pub fn validate_correlation_id(value: &str) -> Result<String, String> {
    if is_delivery_id(value) {
        Ok(value.to_string())
    } else {
        Err("Invalid Jenkins correlation_id".to_string())
    }
}

pub fn validate_commit_sha(value: &str) -> Result<String, String> {
    if value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(value.to_string())
    } else {
        Err("Invalid Jenkins commit_sha".to_string())
    }
}

pub fn validate_sha256(value: &str, label: &str) -> Result<String, String> {
    if value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(value.to_string())
    } else {
        Err(format!("Invalid Jenkins {label}"))
    }
}

pub(super) fn is_control(ch: char) -> bool {
    // Unicode general category Cc.
    (ch as u32) < 0x20 || (0x7f..=0x9f).contains(&(ch as u32))
}

pub fn validate_bounded_text(value: &str, max_bytes: usize, label: &str) -> Result<String, String> {
    validate_bounded_text_mode(value, max_bytes, label, false)
}

pub fn validate_bounded_text_mode(
    value: &str,
    max_bytes: usize,
    label: &str,
    allow_empty: bool,
) -> Result<String, String> {
    if !allow_empty && value.trim().is_empty() {
        return Err(format!("Empty Jenkins {label}"));
    }
    if value.len() > max_bytes {
        return Err(format!("Jenkins {label} exceeds {max_bytes} bytes"));
    }
    if value.chars().any(is_control) {
        return Err(format!("Control character in Jenkins {label}"));
    }
    Ok(value.to_string())
}

/// Bound and strip control characters from an error string
/// before persisting.
pub fn sanitize_error_message(message: &str) -> String {
    sanitize_error_message_fallback(message, "handler_error")
}

pub fn sanitize_error_message_fallback(message: &str, fallback: &str) -> String {
    let cleaned: String = message
        .chars()
        .map(|ch| if is_control(ch) { ' ' } else { ch })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return fallback.to_string();
    }
    if cleaned.len() <= MAX_ERROR_BYTES {
        return cleaned.to_string();
    }
    let mut end = MAX_ERROR_BYTES;
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    let trimmed = cleaned[..end].trim_end();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn validate_int_range(
    value: i64,
    minimum: i64,
    maximum: i64,
    label: &str,
) -> Result<i64, String> {
    if (minimum..=maximum).contains(&value) {
        Ok(value)
    } else {
        Err(format!("Invalid Jenkins {label}"))
    }
}

struct OriginParts {
    scheme: String,
    hostname: String,
    effective_port: u32,
}

fn parse_origin_parts(url: &str) -> Result<OriginParts, String> {
    let invalid = || "Invalid Jenkins URL".to_string();
    let (scheme, rest) = url.split_once("://").ok_or_else(invalid)?;
    if scheme != "https" && scheme != "http" {
        return Err("Jenkins URL must use HTTPS or explicit loopback HTTP".to_string());
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.contains('@') {
        return Err("Jenkins URL must not contain userinfo".to_string());
    }
    let (hostname, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let close = stripped.find(']').ok_or_else(invalid)?;
        let hostname = &stripped[..close];
        let port = if stripped.len() > close + 1 {
            if !stripped[close + 1..].starts_with(':') {
                return Err(invalid());
            }
            Some(
                stripped[close + 2..]
                    .parse::<u32>()
                    .map_err(|_| "Invalid Jenkins URL port".to_string())?,
            )
        } else {
            None
        };
        (hostname.to_string(), port)
    } else {
        match authority.rsplit_once(':') {
            Some((host, port_text))
                if !port_text.is_empty() && port_text.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                (
                    host.to_string(),
                    Some(
                        port_text
                            .parse::<u32>()
                            .map_err(|_| "Invalid Jenkins URL port".to_string())?,
                    ),
                )
            }
            _ => (authority.to_string(), None),
        }
    };
    if hostname.is_empty() {
        return Err("Jenkins URL missing hostname".to_string());
    }
    let hostname = hostname.to_lowercase();
    if scheme == "http" && !matches!(hostname.as_str(), "127.0.0.1" | "::1" | "localhost") {
        return Err("Plain HTTP Jenkins URLs must use an explicit loopback host".to_string());
    }
    let effective_port = port.unwrap_or(if scheme == "https" { 443 } else { 80 });
    if !(1..=65535).contains(&effective_port) {
        return Err("Invalid Jenkins URL port".to_string());
    }
    Ok(OriginParts {
        scheme: scheme.to_string(),
        hostname,
        effective_port,
    })
}

pub fn validate_origin(value: &str) -> Result<String, String> {
    validate_bounded_text(value, MAX_BUILD_URL_BYTES, "origin")?;
    if value.chars().any(|ch| ch.is_whitespace()) {
        return Err("Whitespace in Jenkins origin".to_string());
    }
    // Path/query/fragment inspection on the raw URL.
    let after_authority = value
        .split_once("://")
        .map(|(_, rest)| {
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            &rest[end..]
        })
        .unwrap_or("");
    if after_authority == "/" {
        return Err("Jenkins origin must not end with a trailing slash".to_string());
    }
    if !after_authority.is_empty() {
        return Err("Jenkins origin must not contain path, query, or fragment".to_string());
    }
    let parts = parse_origin_parts(value)?;
    let host_display = if parts.hostname.contains(':') {
        format!("[{}]", parts.hostname)
    } else {
        parts.hostname.clone()
    };
    let default_port = if parts.scheme == "https" { 443 } else { 80 };
    if parts.effective_port == default_port {
        Ok(format!("{}://{}", parts.scheme, host_display))
    } else {
        Ok(format!(
            "{}://{}:{}",
            parts.scheme, host_display, parts.effective_port
        ))
    }
}

pub fn validate_build_url(value: &str, expected_origin: Option<&str>) -> Result<String, String> {
    validate_bounded_text(value, MAX_BUILD_URL_BYTES, "build_url")?;
    if value.chars().any(|ch| ch.is_whitespace()) {
        return Err("Whitespace in Jenkins build_url".to_string());
    }
    if !value.starts_with("https://") && !value.starts_with("http://") {
        return Err("Jenkins build_url must use a lowercase approved scheme".to_string());
    }
    let actual = parse_origin_parts(value)?;
    if let Some(expected_origin) = expected_origin {
        let expected = parse_origin_parts(&validate_origin(expected_origin)?)?;
        if (
            actual.scheme.as_str(),
            actual.hostname.as_str(),
            actual.effective_port,
        ) != (
            expected.scheme.as_str(),
            expected.hostname.as_str(),
            expected.effective_port,
        ) {
            return Err(
                "Jenkins build_url origin does not match configured instance origin".to_string(),
            );
        }
    }
    Ok(value.to_string())
}

// --- UTC timestamps -------------------------------------------------

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// (epoch seconds, microseconds) for a validated ISO-8601
/// timestamp with an explicit offset.
pub(super) fn parse_iso_epoch(value: &str) -> Option<(i64, u32)> {
    let (date, time) = value.split_once(['T', ' '])?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (time, offset_seconds) = if let Some(stripped) = time.strip_suffix('Z') {
        (stripped, 0i64)
    } else {
        // Explicit offsets are required; a missing one remains rejected.
        let index = time.rfind(['+', '-'])?;
        if index == 0 {
            return None;
        }
        let sign = if time.as_bytes()[index] == b'+' {
            1i64
        } else {
            -1i64
        };
        let offset = &time[index + 1..];
        let (hours, minutes) = match offset.split_once(':') {
            Some((hours, minutes)) => (hours.parse::<i64>().ok()?, minutes.parse::<i64>().ok()?),
            None => {
                if offset.len() == 4 {
                    (
                        offset[..2].parse::<i64>().ok()?,
                        offset[2..].parse::<i64>().ok()?,
                    )
                } else {
                    return None;
                }
            }
        };
        (&time[..index], sign * (hours * 3600 + minutes * 60))
    };
    let (time_main, micros) = match time.split_once('.') {
        Some((main, fraction)) => {
            if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let mut digits = fraction.to_string();
            while digits.len() < 6 {
                digits.push('0');
            }
            digits.truncate(6);
            (main, digits.parse::<u32>().ok()?)
        }
        None => (time, 0u32),
    };
    let mut time_parts = time_main.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next()?.parse().ok()?;
    if time_parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let epoch = days * 86400 + hour * 3600 + minute * 60 + second - offset_seconds;
    Some((epoch, micros))
}

pub(crate) fn format_iso_epoch(epoch: i64, micros: u32) -> String {
    let days = epoch.div_euclid(86400);
    let seconds = epoch.rem_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    if micros != 0 {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
    } else {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
    }
}

/// Normalize an ISO-8601 timestamp to the UTC form the DTO
/// carries (Python: parse_utc_timestamp over a string).
pub fn parse_utc_timestamp(value: &str) -> Result<String, String> {
    validate_bounded_text(value, 64, "occurred_at")?;
    let (epoch, micros) = parse_iso_epoch(value)
        .ok_or_else(|| "Invalid Jenkins occurred_at timestamp".to_string())?;
    Ok(format_iso_epoch(epoch, micros))
}

/// The current UTC time in the DTO's normalized form.
pub fn utc_now_iso() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format_iso_epoch(now.as_secs() as i64, now.subsec_micros())
}

pub(super) fn is_uuid36(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            *byte == b'-'
        } else {
            byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)
        }
    })
}

pub(super) fn is_branch_scope(value: &str) -> bool {
    if matches!(value, "main" | "detached") {
        return true;
    }
    if value.contains("..") {
        return false;
    }
    let Some(slug) = value.strip_prefix("branch/") else {
        return false;
    };
    let bytes = slug.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    if bytes.len() == 1 {
        return true;
    }
    bytes.len() <= 58
        && (bytes[bytes.len() - 1].is_ascii_lowercase() || bytes[bytes.len() - 1].is_ascii_digit())
        && bytes[1..bytes.len() - 1].iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}
