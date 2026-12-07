//! Extract bounded diagnostic identities from the failed command's protected log region.
//! Cargo and libtest output can identify a failed test; only the observed exit status
//! determines the stage verdict.
use serde_json::{json, Value};

fn identifier(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 280
        && raw
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '-' | '#'))
}

fn cargo_target(line: &str) -> Option<Value> {
    let raw = line
        .strip_prefix("error: test failed, to rerun pass `")?
        .strip_suffix('`')?;
    let words: Vec<_> = raw.split_ascii_whitespace().take(6).collect();
    let (package, target) = match words.as_slice() {
        ["-p", name, rest @ ..] if identifier(name) => (Some(*name), rest),
        rest => (None, rest),
    };
    match target {
        ["--lib"] => Some(json!({"package":package,"kind":"lib"})),
        [flag @ ("--test" | "--bin"), name] if identifier(name) => {
            Some(json!({"package":package,"kind": &flag[2..], "name":name}))
        }
        _ => None,
    }
}

/// Only accept a counted failure list followed by a Cargo target for that failure.
/// An arbitrary line containing FAILED or a panic message supplies neither identity.
pub(in super::super) fn failed_cases(raw: &[u8]) -> Option<Value> {
    let mut collecting = false;
    let mut names = Vec::new();
    let mut observed = 0usize;
    let mut count = None;
    for bytes in raw.split(|&b| b == b'\n') {
        let line = std::str::from_utf8(bytes)
            .unwrap_or("")
            .trim_end_matches('\r');
        if line == "failures:" {
            names.clear();
            observed = 0;
            count = None;
            collecting = true;
        } else if let Some(summary) = line.strip_prefix("test result: FAILED. ") {
            count = summary
                .split(';')
                .find_map(|p| p.trim().strip_suffix(" failed")?.parse::<usize>().ok())
                .filter(|&n| collecting && n > 0 && n == observed);
            collecting = false;
        } else if let (Some(n), Some(target)) = (count, cargo_target(line)) {
            return Some(json!({"target":target,"cases":names,"failed":n,"omitted":n-names.len()}));
        } else if collecting && !line.is_empty() {
            match line.strip_prefix("    ").filter(|s| identifier(s)) {
                Some(name) => {
                    observed += 1;
                    if names.len() < 32 {
                        names.push(name);
                    }
                }
                None => collecting = false,
            }
        } else if !line.is_empty() {
            count = None;
        }
    }
    None
}
