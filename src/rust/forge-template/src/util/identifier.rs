//! ASCII identifier and method-name validators shared across template layers.

/// Returns true when `s` matches `[A-Za-z_][A-Za-z0-9_]*`.
pub(crate) fn identifier(s: &str) -> bool {
    let mut chars = s.bytes();
    matches!(chars.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && chars.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Returns true when `s` is a non-empty ASCII alphanumeric/underscore method name.
pub(crate) fn method_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
