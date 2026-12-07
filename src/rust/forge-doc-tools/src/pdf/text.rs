use super::types::PdfFont;

pub fn approx_width(text: &str, font: PdfFont, size: f64) -> f64 {
    if font == PdfFont::Courier {
        return text.chars().count() as f64 * size * 0.60;
    }
    let scale = if font == PdfFont::HelveticaBold {
        1.06
    } else {
        1.0
    };
    let mut units = 0.0f64;
    for ch in text.chars() {
        units += match ch {
            ' ' => 0.278,
            'i' | 'l' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' => 0.278,
            'I' | 'j' | 't' | 'f' | 'r' | '-' | '(' | ')' | '/' => 0.333,
            'm' | 'w' | 'M' | 'W' => 0.833,
            'A'..='Z' => 0.667,
            _ => 0.556,
        };
    }
    units * size * scale
}

pub(super) fn pdf_escape_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let mapped = match ch {
            '—' | '–' | '−' => '-',
            '•' | '·' => '*',
            '…' => '.',
            '‘' | '’' => '\'',
            '“' | '”' => '"',
            c if (c as u32) < 128 => c,
            _ => ' ',
        };
        match mapped {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c => out.push(c),
        }
    }
    out
}
