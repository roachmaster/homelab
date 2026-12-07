//! Text measurement and SVG formatting helpers for wireframe sheets.

pub(super) fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            other => out.push(other),
        }
    }
    out
}

/// Deterministic advance-width estimate calibrated to DejaVu Sans / Bold / Mono.
pub fn estimate_text_width(text: &str, size: f64, bold: bool, mono: bool) -> f64 {
    if mono {
        return text.chars().count() as f64 * size * 0.602;
    }
    let bold_scale = if bold { 1.07 } else { 1.0 };
    let mut units = 0.0f64;
    for ch in text.chars() {
        units += match ch {
            ' ' => 0.32,
            'i' | 'l' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | '·' => 0.28,
            'I' | 'j' | 't' | 'f' | 'r' | '-' | '–' | '−' | '(' | ')' | '[' | ']' | '/' => 0.38,
            'm' | 'w' | 'M' | 'W' | '…' => 0.88,
            'A'..='Z' => 0.68,
            '0'..='9' => 0.62,
            '•' | '†' => 0.54,
            _ => 0.57,
        };
    }
    units * size * bold_scale
}

pub(super) fn fmt_num(v: f64) -> String {
    if (v.fract()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}
