//! Pure CI/CD stage grouping, test-result parsing, error
//! extraction, and bounded log chunking. Port of
//! work_cicd_artifacts.py. Untrusted stdout never grants approval
//! or pass status; stage outcomes come solely from protected
//! receipt exit codes and structured verifier results. Console
//! text is strictly redacted and bounded before persistence or
//! portal display. The Python module's regexes are hand-rolled
//! line/substring scans here, matching the crate convention.

use sha2::{Digest, Sha256};

pub const MAX_ERROR_EXCERPT_BYTES: usize = 4096;
pub const MAX_STAGE_LOG_BYTES: usize = 262144;
pub const LOG_CHUNK_BYTES: usize = 16384;
pub const MAX_LOG_CHUNKS: usize = 16;
pub const MAX_TEST_CASES: usize = 64;

/// Concise logical stage dots (<= 16 nodes) for v3 granular phases.
pub const BRANCH_LOGICAL_STAGES: [(&str, &str); 6] = [
    ("preflight-format", "Preflight & Format"),
    ("imports-deps", "Imports & Deps"),
    ("compile", "Compile"),
    ("unit-tests", "Unit & In-Memory Tests"),
    ("lint-contracts", "Lint & UI Contracts"),
    ("in-memory-backend", "In-Memory Backend"),
];

pub const MAIN_LOGICAL_STAGES: [(&str, &str); 4] = [
    ("ci-verified", "CI Verified"),
    ("real-browser", "Real Browser (28 groups)"),
    ("backend-suites", "Backend DB Suites"),
    ("portal-release", "Portal Release"),
];

pub(super) const NON_TEST_PHASE_KINDS: [&str; 3] = ["formatting", "compilation", "lint"];
pub(super) const NON_TEST_PHASE_IDS: [&str; 12] = [
    "source-preflight",
    "formatting",
    "imports",
    "dependencies",
    "all-features-build",
    "all-features-check",
    "all-features-test-compile",
    "all-features-test-release-compile",
    "ui-compilation",
    "all-features-lint",
    "all-features-doc",
    "ui-contracts",
];

/// Map one v3 phase into its concise primary logical stage dot
/// (id, label).
pub fn logical_stage_for_v3_phase(
    phase_id: &str,
    phase_kind: &str,
    pipeline_scope: &str,
) -> (String, String) {
    let pair = |(id, label): (&str, &str)| (id.to_string(), label.to_string());
    if pipeline_scope == "main" {
        if phase_id == "browser-journeys" || phase_kind == "browser" {
            return pair(("real-browser", "Real Browser (28 groups)"));
        }
        if phase_id == "backend-main" {
            return pair(("backend-suites", "Backend DB Suites"));
        }
        if phase_id == "portal-release" {
            return pair(("portal-release", "Portal Release"));
        }
        return pair(("ci-verified", "CI Verified"));
    }
    if ["source-preflight", "script-tests", "formatting"].contains(&phase_id)
        || phase_kind == "formatting"
    {
        return pair(("preflight-format", "Preflight & Format"));
    }
    if ["imports", "dependencies"].contains(&phase_id) {
        return pair(("imports-deps", "Imports & Deps"));
    }
    if phase_kind == "compilation"
        || phase_id.ends_with("-test-compile")
        || phase_id == "ui-compilation"
    {
        return pair(("compile", "Compile"));
    }
    if phase_id == "backend-memory" {
        return pair(("in-memory-backend", "In-Memory Backend"));
    }
    if phase_kind == "lint" || ["all-features-doc", "ui-contracts"].contains(&phase_id) {
        return pair(("lint-contracts", "Lint & UI Contracts"));
    }
    pair(("unit-tests", "Unit & In-Memory Tests"))
}

pub(super) fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// Decode bytes the way Python's errors='ignore' does: valid UTF-8
/// sequences are kept, invalid bytes are dropped.
pub(super) fn decode_ignore(data: &[u8]) -> String {
    let mut out = String::new();
    let mut rest = data;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                return out;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if valid > 0 {
                    out.push_str(std::str::from_utf8(&rest[..valid]).unwrap_or(""));
                }
                let skip = error.error_len().unwrap_or(rest.len() - valid);
                rest = &rest[valid + skip..];
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Redaction

/// Find a `-----BEGIN <LABEL>PRIVATE KEY-----` marker at or after
/// `from`; returns (start, end) of the marker.
pub(super) fn find_key_marker(text: &str, from: usize, kind: &str) -> Option<(usize, usize)> {
    let needle = format!("-----{kind} ");
    let mut search = from;
    while let Some(offset) = text[search..].find(&needle) {
        let start = search + offset;
        let label_start = start + needle.len();
        // The label class is greedy with backtracking in the regex:
        // try the longest label run first, shortening until the
        // literal suffix matches.
        let mut run_end = label_start;
        for ch in text[label_start..].chars() {
            if ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == ' ' {
                run_end += ch.len_utf8();
            } else {
                break;
            }
        }
        let mut cursor = run_end;
        loop {
            if text[cursor..].starts_with("PRIVATE KEY-----") {
                return Some((start, cursor + "PRIVATE KEY-----".len()));
            }
            if cursor == label_start {
                break;
            }
            cursor -= 1;
            while !text.is_char_boundary(cursor) {
                cursor -= 1;
            }
        }
        search = start + needle.len();
    }
    None
}

pub(super) fn redact_private_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some((start, begin_end)) = find_key_marker(text, cursor, "BEGIN") {
        let Some((_end_start, end)) = find_key_marker(text, start, "END") else {
            // No closing marker: the begin marker stays literal and
            // the scan continues after it.
            out.push_str(&text[cursor..begin_end]);
            cursor = begin_end;
            continue;
        };
        out.push_str(&text[cursor..start]);
        out.push_str("[REDACTED_PRIVATE_KEY]");
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

pub(super) fn take_while_count(text: &str, start: usize, pred: impl Fn(char) -> bool) -> usize {
    let mut count = 0;
    for ch in text[start..].chars() {
        if pred(ch) {
            count += ch.len_utf8();
        } else {
            break;
        }
    }
    count
}

/// Try the token alternatives at byte position `start`; returns the
/// match end. Mirrors _TOKEN_RE's alternation.
pub(super) fn token_match_at(text: &str, start: usize) -> Option<usize> {
    let rest = &text[start..];
    let alnum = |ch: char| ch.is_ascii_alphanumeric();
    if rest.len() >= 5
        && rest.as_bytes().starts_with(b"gh")
        && b"pousr".contains(&rest.as_bytes()[2])
        && rest.as_bytes()[3] == b'_'
    {
        let taken = take_while_count(text, start + 4, alnum);
        if text[start + 4..start + 4 + taken].chars().count() >= 20 {
            return Some(start + 4 + taken);
        }
    }
    if let Some(stripped) = rest.strip_prefix("github_pat_") {
        let taken = take_while_count(text, start + 11, |ch| alnum(ch) || ch == '_');
        if stripped[..taken].chars().count() >= 30 {
            return Some(start + 11 + taken);
        }
    }
    if let Some(stripped) = rest.strip_prefix("AIza") {
        let taken = take_while_count(text, start + 4, |ch| alnum(ch) || ch == '-' || ch == '_');
        if stripped[..taken].chars().count() >= 25 {
            return Some(start + 4 + taken);
        }
    }
    if let Some(stripped) = rest.strip_prefix("ya29.") {
        let taken = take_while_count(text, start + 5, |ch| alnum(ch) || ch == '-' || ch == '_');
        if stripped[..taken].chars().count() >= 25 {
            return Some(start + 5 + taken);
        }
    }
    if let Some(stripped) = rest.strip_prefix("Bearer") {
        let after = &stripped[0..];
        let ws = take_while_count(after, 0, |ch: char| ch.is_whitespace());
        if ws > 0 {
            let token_start = start + 6 + ws;
            let taken =
                take_while_count(text, token_start, |ch| alnum(ch) || "._~+/=-".contains(ch));
            if text[token_start..token_start + taken].chars().count() >= 16 {
                return Some(token_start + taken);
            }
        }
    }
    None
}

pub(super) fn redact_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while cursor < text.len() {
        if let Some(end) = token_match_at(text, cursor) {
            out.push_str("[REDACTED_TOKEN]");
            cursor = end;
        } else {
            let ch = text[cursor..].chars().next().unwrap();
            out.push(ch);
            cursor += ch.len_utf8();
        }
    }
    out
}

/// Decode, strip secrets and unsafe control chars, and bound
/// console text.
pub fn redact_console_text(raw: &[u8], max_bytes: usize) -> String {
    redact_console_str(&String::from_utf8_lossy(raw), max_bytes)
}

pub fn redact_console_str(raw: &str, max_bytes: usize) -> String {
    let mut text = raw.replace("\r\n", "\n").replace('\r', "\n");
    text = redact_private_keys(&text);
    text = redact_tokens(&text);
    let cleaned: String = text
        .chars()
        .map(|ch| {
            if ch == '\n' || ch == '\t' || !ch.is_control() {
                ch
            } else {
                ' '
            }
        })
        .collect();
    let encoded = cleaned.as_bytes();
    if encoded.len() > max_bytes {
        // Preserve the tail where failure diagnostics live, with an
        // explicit header.
        let marker = "[... truncated to bounded diagnostic tail ...]\n";
        let budget = max_bytes.saturating_sub(marker.len());
        let tail = decode_ignore(&encoded[encoded.len().saturating_sub(budget)..]);
        return format!("{marker}{tail}");
    }
    cleaned
}

// ---------------------------------------------------------------------------
// Log spans

pub(super) fn parse_marker_line(line: &[u8], prefix: &str) -> Option<i64> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let digits = line.strip_prefix(prefix.as_bytes())?;
    if digits.is_empty() || !digits.iter().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// Extract per-check byte spans from FORGE_FIXED_CHECK_START/END
/// markers.
pub fn split_log_spans_from_bytes(
    raw_log: &[u8],
) -> std::collections::BTreeMap<i64, (usize, usize)> {
    let mut starts: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    let mut ends: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    let mut offset = 0;
    for line in raw_log.split(|byte| *byte == b'\n') {
        let line_start = offset;
        let line_end = offset + line.len();
        if let Some(idx) = parse_marker_line(line, "FORGE_FIXED_CHECK_START ") {
            // Match end is after an optional \r, i.e. at line_end;
            // the span starts after the newline when one exists.
            let has_newline = line_end < raw_log.len();
            starts.insert(idx, line_end + usize::from(has_newline));
        } else if let Some(idx) = parse_end_marker_line(line) {
            ends.insert(idx, line_start);
        }
        offset = line_end + 1;
    }
    let mut spans = std::collections::BTreeMap::new();
    for (idx, start_pos) in starts {
        let end_pos = ends.get(&idx).copied().unwrap_or(raw_log.len());
        if end_pos >= start_pos {
            spans.insert(idx, (start_pos, end_pos));
        }
    }
    spans
}

mod parser;

use parser::parse_end_marker_line;
pub use parser::{
    chunk_stage_log, extract_error_excerpt, extract_stage_evidence_from_receipt,
    parse_test_summary, truncate_chars, StageEvidenceParams,
};

#[cfg(test)]
mod tests;
