use std::fmt::Write as _;

use crate::ports::DocError;

/// Normalize CSS `rgba(r, g, b, a)` paint attributes in SVG text to SVG 1.1 `#rrggbb` + `*-opacity`.
pub fn inkscape_compatible_svg(svg_text: &str) -> Result<String, DocError> {
    let mut result = svg_text.to_string();
    for (attr, opacity_attr) in [
        ("fill", "fill-opacity"),
        ("stroke", "stroke-opacity"),
        ("stop-color", "stop-opacity"),
    ] {
        let pattern = format!(r#"{attr}="rgba("#);
        let mut next = String::with_capacity(result.len());
        let mut cursor = 0usize;
        while let Some(rel_idx) = result[cursor..].find(&pattern) {
            let start = cursor + rel_idx;
            next.push_str(&result[cursor..start]);
            let inner_start = start + pattern.len();
            let Some(close_rel) = result[inner_start..].find(")\"") else {
                return Err(DocError::Validation(
                    "unterminated rgba(...) attribute".into(),
                ));
            };
            let inside = &result[inner_start..inner_start + close_rel];
            let parts: Vec<&str> = inside.split(',').map(str::trim).collect();
            if parts.len() != 4 {
                return Err(DocError::Validation(format!(
                    "Invalid SVG paint color: rgba({inside})"
                )));
            }
            let r: u8 = parts[0].parse().map_err(|_| {
                DocError::Validation(format!("Invalid SVG paint color: rgba({inside})"))
            })?;
            let g: u8 = parts[1].parse().map_err(|_| {
                DocError::Validation(format!("Invalid SVG paint color: rgba({inside})"))
            })?;
            let b: u8 = parts[2].parse().map_err(|_| {
                DocError::Validation(format!("Invalid SVG paint color: rgba({inside})"))
            })?;
            let alpha: f64 = parts[3].parse().map_err(|_| {
                DocError::Validation(format!("Invalid SVG paint color: rgba({inside})"))
            })?;
            if !(0.0..=1.0).contains(&alpha) {
                return Err(DocError::Validation(format!(
                    "Invalid SVG paint color: rgba({inside})"
                )));
            }
            let _ = write!(
                next,
                r##"{attr}="#{r:02x}{g:02x}{b:02x}" {opacity_attr}="{alpha:.6}""##
            );
            cursor = inner_start + close_rel + 2;
        }
        next.push_str(&result[cursor..]);
        result = next;
    }
    Ok(result)
}

#[cfg(test)]
#[path = "../pdf_test.rs"]
mod tests;
