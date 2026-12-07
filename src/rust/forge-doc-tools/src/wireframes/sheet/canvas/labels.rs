//! Text rendering for wireframe sheets.

use crate::ports::DocError;
use crate::wireframes::C_INK;

use super::Sheet;
use super::super::text::{estimate_text_width, fmt_num, xml_escape};

impl Sheet {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::wireframes) fn text(
        &mut self,
        x: f64,
        y: f64,
        s: &str,
        size: f64,
        color: Option<&str>,
        bold: bool,
        mono: bool,
        anchor: &str,
        maxw: Option<f64>,
    ) -> Result<(), DocError> {
        let width = estimate_text_width(s, size, bold, mono);
        let start = match anchor {
            "end" => x - width,
            "middle" => x - width / 2.0,
            _ => x,
        };
        if let Some(limit) = maxw {
            if width > limit + 1.5 {
                return Err(DocError::Validation(format!(
                    "Text too wide: {s:?}: {width:.1}>{limit}"
                )));
            }
        }
        if start < -0.5
            || start + width > self.w as f64 + 1.5
            || y - size < 0.0
            || y + 4.0 > self.h as f64
        {
            return Err(DocError::Validation(format!("Text outside sheet: {s:?}")));
        }
        self.text_count += 1;
        let family = if mono {
            "DejaVu Sans Mono, sans-serif"
        } else {
            "DejaVu Sans, sans-serif"
        };
        let weight = if bold { 700 } else { 400 };
        let fill = color.unwrap_or(C_INK);
        self.add(format!(
            r#"<text x="{}" y="{}" font-family="{family}" font-size="{}" fill="{fill}" font-weight="{weight}" text-anchor="{anchor}">{}</text>"#,
            fmt_num(x),
            fmt_num(y),
            fmt_num(size),
            xml_escape(s)
        ));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::wireframes) fn multiline(
        &mut self,
        x: f64,
        y: f64,
        lines: &[&str],
        size: f64,
        color: Option<&str>,
        bold: bool,
        step: f64,
        maxw: Option<f64>,
    ) -> Result<(), DocError> {
        for (i, line) in lines.iter().enumerate() {
            self.text(
                x,
                y + i as f64 * step,
                line,
                size,
                color,
                bold,
                false,
                "start",
                maxw,
            )?;
        }
        Ok(())
    }
}
