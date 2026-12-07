//! Mechanical hallucination tripwires: repeated lines and invented crate modules.

use std::collections::BTreeSet;

/// Return the first non-empty line repeated 6+ times consecutively (7 identical lines in a row),
/// matching `llm.py:_loop_line` (`run` increments on matches starting from 0, tripping at `run >= 6`).
pub fn find_loop_line(text: &str) -> Option<String> {
    let mut prev: Option<&str> = None;
    let mut run: usize = 0;
    for line in text.lines() {
        let s = line.trim();
        if !s.is_empty() && prev == Some(s) {
            run += 1;
            if run >= 6 {
                return Some(s.to_string());
            }
        } else {
            prev = Some(s);
            run = 0;
        }
    }
    None
}

/// Detect `use crate::<module>` references naming modules absent from `known_modules`.
pub fn find_invented_modules(text: &str, known_modules: &BTreeSet<String>) -> Vec<String> {
    let mut used = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if &bytes[i..i + 3] == b"use" && bytes[i + 3].is_ascii_whitespace() {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes[j..].starts_with(b"crate::") {
                let start = j + b"crate::".len();
                if start < bytes.len()
                    && (bytes[start].is_ascii_lowercase() || bytes[start] == b'_')
                {
                    let mut end = start + 1;
                    while end < bytes.len()
                        && (bytes[end].is_ascii_lowercase()
                            || bytes[end].is_ascii_digit()
                            || bytes[end] == b'_')
                    {
                        end += 1;
                    }
                    let module = &text[start..end];
                    if !known_modules.contains(module) {
                        used.insert(module.to_string());
                    }
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    used.into_iter().collect()
}
