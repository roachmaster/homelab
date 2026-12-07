//! Model-output parsing: fence stripping and NEED-line splits.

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
