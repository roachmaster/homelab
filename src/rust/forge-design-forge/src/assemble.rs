//! Pure packet assembly, output parsing, and mechanical hallucination tripwires.

mod packet;

#[cfg(test)]
mod tests;

pub use packet::{build_lean_repair_packet, build_packet, ANSWER, SYSTEM_PROMPT};

use crate::model::CrateSpec;
use std::collections::BTreeSet;

/// Default `Cargo.toml` emitted when no `crate.json` exists in the design store.
pub const CARGO_TOML_DEFAULT: &str = "[package]\n\
name = \"house-animals\"\n\
version = \"0.1.0\"\n\
edition = \"2021\"\n";

/// Approximate token count matching Python `round(len(text) / 4)` (round-half-to-even).
pub fn approx_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    let q = chars / 4;
    let r = chars % 4;
    match r {
        0 | 1 => q,
        2 => {
            if q.is_multiple_of(2) {
                q
            } else {
                q + 1
            }
        }
        _ => q + 1,
    }
}

/// Render `Cargo.toml` for the generated output crate.
pub fn cargo_toml_content(spec: Option<&CrateSpec>) -> String {
    match spec {
        None => CARGO_TOML_DEFAULT.to_string(),
        Some(spec) => {
            let mut lines = vec![
                "[package]".to_string(),
                format!("name = \"{}\"", spec.package),
                "version = \"0.1.0\"".to_string(),
                format!("edition = \"{}\"", spec.edition),
                String::new(),
                "[dependencies]".to_string(),
            ];
            lines.extend(spec.dependencies.iter().cloned());
            let mut out = lines.join("\n");
            out.push('\n');
            out
        }
    }
}

/// Strip a single outer markdown code fence (```` ```lang\n...\n``` ````) if present.
pub fn strip_fences(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        if let Some(nl) = rest.find('\n') {
            let lang = &rest[..nl];
            if lang.bytes().all(|b| b.is_ascii_lowercase()) {
                let body = &rest[nl + 1..];
                if let Some(inner) = body.strip_suffix("```") {
                    return inner.strip_suffix('\n').unwrap_or(inner).trim().to_string();
                }
            }
        }
    }
    trimmed.to_string()
}

/// Split model output into `(need_lines, code)` after stripping outer fences.
pub fn split_needs(text: &str) -> (Vec<String>, String) {
    let stripped = strip_fences(text);
    let mut needs = Vec::new();
    let mut code = Vec::new();
    for line in stripped.lines() {
        let t = line.trim();
        if t.starts_with("NEED:") {
            needs.push(t.to_string());
        } else {
            code.push(line);
        }
    }
    (needs, code.join("\n").trim().to_string())
}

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

/// Truncate a string to at most `max_chars` Unicode scalar values.
pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}
