//! Strict JSON parsing that rejects duplicate object keys.

use serde_json::Value;

/// Parse JSON rejecting duplicate object keys (Python's
/// object_pairs_hook=unique).
pub fn parse_strict_json(raw: &[u8]) -> Result<Value, String> {
    let text = std::str::from_utf8(raw).map_err(|error| error.to_string())?;
    check_duplicates(text)?;
    serde_json::from_str(text).map_err(|error| error.to_string())
}

fn check_duplicates(text: &str) -> Result<(), String> {
    let bytes = text.as_bytes();
    let mut stack: Vec<Option<std::collections::HashSet<String>>> = Vec::new();
    let mut index = 0usize;
    let mut expect_key = false;
    while index < bytes.len() {
        match bytes[index] {
            b'{' => {
                stack.push(Some(std::collections::HashSet::new()));
                expect_key = true;
                index += 1;
            }
            b'[' => {
                stack.push(None);
                expect_key = false;
                index += 1;
            }
            b'}' | b']' => {
                stack.pop();
                expect_key = false;
                index += 1;
            }
            b':' => {
                expect_key = false;
                index += 1;
            }
            b',' => {
                expect_key = matches!(stack.last(), Some(Some(_)));
                index += 1;
            }
            b'"' => {
                let (value, next) = scan_string(text, index)?;
                if expect_key {
                    if let Some(Some(keys)) = stack.last_mut() {
                        if !keys.insert(value) {
                            return Err("duplicate JSON field".to_string());
                        }
                    }
                    expect_key = false;
                }
                index = next;
            }
            _ => {
                index += 1;
            }
        }
    }
    Ok(())
}

fn scan_string(text: &str, start: usize) -> Result<(String, usize), String> {
    let bytes = text.as_bytes();
    let mut index = start + 1;
    let mut out = String::new();
    while index < bytes.len() {
        match bytes[index] {
            b'"' => return Ok((out, index + 1)),
            b'\\' => {
                let escaped = bytes.get(index + 1).copied().unwrap_or(0);
                match escaped {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'u' => {
                        let hex = text.get(index + 2..index + 6).ok_or("bad unicode escape")?;
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| "bad unicode escape".to_string())?;
                        out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                        index += 4;
                    }
                    _ => return Err("bad escape".to_string()),
                }
                index += 2;
            }
            _ => {
                // Copy one UTF-8 character.
                let ch_len = utf8_len(bytes[index]);
                out.push_str(&text[index..index + ch_len]);
                index += ch_len;
            }
        }
    }
    Err("unterminated string".to_string())
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else {
        4
    }
}
