//! Admission errors and field checks for Studio requests.

#[cfg(feature = "server")]
use serde_json::Value;

use crate::store::StoreError;

pub struct Rejected {
    pub status: u16,
    pub code: String,
}

impl Rejected {
    pub(super) fn new(status: u16, code: &str) -> Rejected {
        Rejected {
            status,
            code: code.to_string(),
        }
    }
}

#[cfg(feature = "server")]
pub(super) type ServiceResult<T> = Result<T, Rejected>;

#[cfg(feature = "server")]
pub(super) fn invalid() -> Rejected {
    Rejected::new(400, "invalid_request")
}

#[cfg(feature = "server")]
pub(super) fn not_found() -> Rejected {
    Rejected::new(404, "not_found")
}

impl From<StoreError> for Rejected {
    fn from(error: StoreError) -> Rejected {
        match error {
            StoreError::Rejected { status, code } => Rejected { status, code },
            // psycopg2.Error maps to 503 unavailable in the handler.
            StoreError::Db(_) => Rejected::new(503, "unavailable"),
        }
    }
}

pub fn alias_ok(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

pub fn revision_ok(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn build_id_ok(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    if parts.len() != 5 {
        return false;
    }
    let lengths = [8, 4, 4, 4, 12];
    parts.iter().zip(lengths).all(|(part, length)| {
        part.len() == length
            && part
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

pub fn intent_ok(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

#[cfg(feature = "server")]
pub(super) fn checked_keys(
    body: &Value,
    required: &[&str],
    optional: &[&str],
) -> ServiceResult<()> {
    let object = body.as_object().ok_or_else(invalid)?;
    for key in required {
        if !object.contains_key(*key) {
            return Err(invalid());
        }
    }
    for key in object.keys() {
        if !required.contains(&key.as_str()) && !optional.contains(&key.as_str()) {
            return Err(invalid());
        }
    }
    Ok(())
}

#[cfg(feature = "server")]
pub(super) fn is_int(value: &Value) -> bool {
    value.is_i64() || value.is_u64()
}
