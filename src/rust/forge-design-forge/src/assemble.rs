//! Pure packet assembly, output parsing, and mechanical hallucination tripwires.

use crate::model::{Card, CrateSpec, DesignForgeError, DesignStore};
use std::collections::BTreeSet;

/// Standing system prompt for design-packet code generation.
pub const SYSTEM_PROMPT: &str = "You are a code generator working from a design packet.\n\
Output ONLY the complete Rust source file for the target: no markdown fences, no commentary, no explanation.\n\
Implement the target's public signature exactly as given. Use collaborator interfaces exactly as given; do not invent methods, fields or types for them.\n\
If anything you need (a type, an interface, a rule) is NOT in the packet, output exactly one line:\n\
NEED: <what is missing>\n\
and nothing else.";

/// Standing Round-2 clarification appended when the model answers NEED-only.
pub const ANSWER: &str = "\n\n# Answer to your context request\n\
Everything you asked for is already in this packet, under \"Collaborator interfaces\".\n\
Collaborator implementations are deliberately withheld: program against their signatures only.\n\
Import the traits you call methods on. Generate the file now; do not repeat the NEED.";

/// Default `Cargo.toml` emitted when no `crate.json` exists in the design store.
pub const CARGO_TOML_DEFAULT: &str = "[package]\n\
name = \"house-animals\"\n\
version = \"0.1.0\"\n\
edition = \"2021\"\n";

/// Build the smallest honest context packet for `target_id`.
pub fn build_packet(target_id: &str, store: &DesignStore) -> Result<String, DesignForgeError> {
    let card = store
        .cards
        .get(target_id)
        .ok_or_else(|| DesignForgeError::MissingCard(target_id.to_string()))?;
    Ok(format_packet(card, store))
}

/// Build a lean repair packet (house rules + target card only; no collaborators or glossary).
pub fn build_lean_repair_packet(
    target_id: &str,
    store: &DesignStore,
) -> Result<String, DesignForgeError> {
    let card = store
        .cards
        .get(target_id)
        .ok_or_else(|| DesignForgeError::MissingCard(target_id.to_string()))?;
    let mut lean = card.clone();
    lean.collaborators.clear();
    lean.glossary.clear();
    let mut lean_store = DesignStore {
        cards: Default::default(),
        glossary: Default::default(),
        rules: store.rules.clone(),
        crate_spec: None,
    };
    lean_store.cards.insert(target_id.to_string(), lean.clone());
    Ok(format_packet(&lean, &lean_store))
}

fn format_packet(card: &Card, store: &DesignStore) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("# House rules".to_string());
    for rule in &store.rules {
        lines.push(format!("- {rule}"));
    }
    lines.push(String::new());

    let terms: Vec<(&str, &str)> = card
        .glossary
        .iter()
        .filter_map(|t| store.glossary.get(t).map(|m| (t.as_str(), m.as_str())))
        .collect();
    if !terms.is_empty() {
        lines.push("# Domain language (only the terms this class touches)".to_string());
        for (term, meaning) in terms {
            lines.push(format!("- {term}: {meaning}"));
        }
        lines.push(String::new());
    }

    lines.push(format!(
        "# Target: {} ({}) -> write the file {}",
        card.id, card.kind, card.file
    ));
    lines.push(format!("Summary: {}", card.summary));
    lines.push("Responsibilities:".to_string());
    for resp in &card.responsibilities {
        lines.push(format!("- {resp}"));
    }
    if !card.invariants.is_empty() {
        lines.push("Invariants:".to_string());
        for inv in &card.invariants {
            lines.push(format!("- {inv}"));
        }
    }
    lines.push(format!(
        "Public signature to implement exactly:\n{}",
        card.signature
    ));
    if let Some(pattern) = &card.pattern {
        if !pattern.is_empty() {
            lines.push(format!(
                "Decided pattern for this file (implement with this structure):\n{pattern}"
            ));
        }
    }
    if let Some(idioms) = &card.idioms {
        if !idioms.is_empty() {
            lines.push(format!(
                "External-crate idioms (exact signatures - use these, do not guess crate APIs):\n{idioms}"
            ));
        }
    }
    let collabs: Vec<&Card> = card
        .collaborators
        .iter()
        .filter_map(|cid| store.cards.get(cid))
        .collect();
    if !collabs.is_empty() {
        lines.push(String::new());
        lines.push(
            "# Collaborator interfaces (signatures only, no implementations exist in this packet)"
                .to_string(),
        );
        for collab in collabs {
            lines.push(format!("## {}: {}", collab.id, collab.summary));
            lines.push(collab.signature.clone());
        }
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_fences_handles_rust_and_bare_fences() {
        assert_eq!(strip_fences("```rust\nfn a() {}\n```"), "fn a() {}");
        assert_eq!(strip_fences("```\nfn b() {}\n```"), "fn b() {}");
        assert_eq!(strip_fences("fn c() {}"), "fn c() {}");
    }

    #[test]
    fn split_needs_separates_need_lines_from_code() {
        let (needs, code) = split_needs("```rust\nNEED: foo\nfn x() {}\n```");
        assert_eq!(needs, vec!["NEED: foo"]);
        assert_eq!(code, "fn x() {}");
    }

    #[test]
    fn loop_line_trips_at_six_consecutive_repeats() {
        let six_lines = ["let x = 1;"; 6].join("\n");
        assert_eq!(find_loop_line(&six_lines), None);
        let seven_lines = ["let x = 1;"; 7].join("\n");
        assert_eq!(find_loop_line(&seven_lines).as_deref(), Some("let x = 1;"));
    }

    #[test]
    fn invented_modules_detects_missing_crate_imports() {
        let known: BTreeSet<String> = ["animal", "dog"].into_iter().map(String::from).collect();
        let code = "use crate::animal::Animal;\nuse crate::feeding_schedule::Plan;\nuse crate::dog::Dog;\n";
        assert_eq!(
            find_invented_modules(code, &known),
            vec!["feeding_schedule"]
        );
    }

    #[test]
    fn approx_tokens_matches_round_half_to_even() {
        assert_eq!(approx_tokens("abcd"), 1);
        assert_eq!(approx_tokens("abcdef"), 2); // 6 / 4 = 1.5 -> 2
        assert_eq!(approx_tokens("abcdefghij"), 2); // 10 / 4 = 2.5 -> 2
    }
}
