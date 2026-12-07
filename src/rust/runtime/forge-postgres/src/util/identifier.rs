//! Quotes a PostgreSQL identifier drawn from validated resource metadata.

pub(crate) fn quote_identifier(value: &str) -> Option<String> {
    let mut bytes = value.bytes();
    if value.len() <= 63
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        Some(format!("\"{value}\""))
    } else {
        None
    }
}
