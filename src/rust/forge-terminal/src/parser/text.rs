use std::ffi::OsStr;

/// Escape native encoded bytes, without lossy UTF-8 conversion or terminal control.
pub fn quote_os(value: &OsStr) -> String {
    let mut output = String::from("\"");
    for byte in value.as_encoded_bytes() {
        match byte {
            b'"' => output.push_str("\\\""),
            b'\\' => output.push_str("\\\\"),
            0x20..=0x7e => output.push(char::from(*byte)),
            _ => {
                use std::fmt::Write;
                let _ = write!(output, "\\x{byte:02x}");
            }
        }
    }
    output.push('"');
    output
}

pub fn safe_text(text: &str) -> String {
    text.chars().flat_map(char::escape_default).collect()
}
