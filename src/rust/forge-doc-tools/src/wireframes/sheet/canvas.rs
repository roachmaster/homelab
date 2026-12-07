//! Bounds-checked wireframe SVG canvas.

use crate::ports::DocError;

use super::super::*;
use super::text::{estimate_text_width, fmt_num, xml_escape};

/// Bounds-checked wireframe SVG canvas.
#[derive(Clone, Debug)]
pub struct Sheet {
    pub w: u32,
    pub h: u32,
    parts: Vec<String>,
    pub text_count: usize,
}

impl Sheet {
    pub fn new(width: u32, height: u32, title: &str, description: &str) -> Self {
        let mut s = Self {
            w: width,
            h: height,
            parts: vec![
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img" aria-labelledby="title desc">"#
                ),
                format!(r#"<title id="title">{}</title>"#, xml_escape(title)),
                format!(r#"<desc id="desc">{}</desc>"#, xml_escape(description)),
            ],
            text_count: 0,
        };
        s.rect(
            0.0,
            0.0,
            width as f64,
            height as f64,
            C_WHITE,
            None,
            0.0,
            None,
        );
        s
    }

    pub(in crate::wireframes) fn add(&mut self, line: String) {
        self.parts.push(line);
    }

    pub(in crate::wireframes) fn group(&mut self, name: &str) {
        self.add(format!(r#"<g id="{name}">"#));
    }

    pub(in crate::wireframes) fn end(&mut self) {
        self.add("</g>".into());
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::wireframes) fn rect(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        fill: &str,
        stroke: Option<&str>,
        r: f64,
        dash: Option<&str>,
    ) {
        let mut line = format!(
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{fill}""#,
            fmt_num(x),
            fmt_num(y),
            fmt_num(w),
            fmt_num(h),
            fmt_num(r)
        );
        if let Some(st) = stroke {
            line.push_str(&format!(r#" stroke="{st}""#));
        }
        if let Some(d) = dash {
            line.push_str(&format!(r#" stroke-dasharray="{d}""#));
        }
        line.push_str("/>");
        self.add(line);
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::wireframes) fn line(
        &mut self,
        x: f64,
        y: f64,
        x2: f64,
        y2: f64,
        color: Option<&str>,
        width: f64,
        dash: Option<&str>,
    ) {
        let col = color.unwrap_or(C_LINE);
        let mut s = format!(
            r#"<path d="M{} {} L{} {}" fill="none" stroke="{col}" stroke-width="{}""#,
            fmt_num(x),
            fmt_num(y),
            fmt_num(x2),
            fmt_num(y2),
            fmt_num(width)
        );
        if let Some(d) = dash {
            s.push_str(&format!(r#" stroke-dasharray="{d}""#));
        }
        s.push_str("/>");
        self.add(s);
    }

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

    #[allow(clippy::too_many_arguments)]
    pub(in crate::wireframes) fn button(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        primary: bool,
        disabled: bool,
        focus: bool,
    ) -> Result<(), DocError> {
        self.rect(
            x,
            y,
            w,
            30.0,
            if primary { C_BLUE } else { C_WHITE },
            Some(C_LINE),
            3.0,
            None,
        );
        let col = if primary {
            C_WHITE
        } else if disabled {
            C_DISABLED
        } else {
            C_INK
        };
        self.text(
            x + w / 2.0,
            y + 20.0,
            label,
            14.0,
            Some(col),
            primary,
            false,
            "middle",
            Some(w - 12.0),
        )?;
        if focus {
            self.rect(
                x - 3.0,
                y - 3.0,
                w + 6.0,
                36.0,
                "none",
                Some(C_BLUE),
                4.0,
                Some("3 2"),
            );
        }
        Ok(())
    }

    pub(in crate::wireframes) fn selector(&mut self, x: f64, y: f64, w: f64, label: &str) -> Result<(), DocError> {
        self.rect(x, y, w, 30.0, C_WHITE, Some(C_LINE), 3.0, None);
        self.text(
            x + 10.0,
            y + 20.0,
            label,
            14.0,
            None,
            false,
            false,
            "start",
            Some(w - 32.0),
        )?;
        self.chevron(x + w - 20.0, y + 12.0, true);
        Ok(())
    }

    pub(in crate::wireframes) fn chevron(&mut self, x: f64, y: f64, down: bool) {
        let (dx1, dy1, dx2, dy2) = if down { (4, 4, 4, -4) } else { (0, 8, 5, -4) };
        self.add(format!(
            r#"<path d="M{} {} l{dx1} {dy1} l{dx2} {dy2}" stroke="{C_MUTED}" stroke-width="1.5" fill="none"/>"#,
            fmt_num(x),
            fmt_num(y)
        ));
    }

    pub(in crate::wireframes) fn fileicon(&mut self, x: f64, y: f64, folder: bool) {
        if folder {
            self.add(format!(
                r#"<path d="M{} {} h5 l2 2 h8 v10 h-15 z" fill="none" stroke="{C_MUTED}" stroke-width="1.2"/>"#,
                fmt_num(x),
                fmt_num(y + 3.0)
            ));
        } else {
            self.add(format!(
                r#"<path d="M{} {} h8 l4 4 v12 h-12 z M{} {} v4 h4" fill="none" stroke="{C_MUTED}" stroke-width="1.2"/>"#,
                fmt_num(x + 2.0),
                fmt_num(y + 1.0),
                fmt_num(x + 10.0),
                fmt_num(y + 1.0)
            ));
        }
    }

    pub(in crate::wireframes) fn num(&mut self, x: f64, y: f64, n: u32) -> Result<(), DocError> {
        self.add(format!(
            r#"<circle cx="{}" cy="{}" r="11" fill="{C_WHITE}" stroke="{C_BLUE}" stroke-width="1.5"/>"#,
            fmt_num(x),
            fmt_num(y)
        ));
        self.text(
            x,
            y + 4.0,
            &n.to_string(),
            12.0,
            Some(C_BLUE),
            true,
            false,
            "middle",
            None,
        )
    }

    pub(in crate::wireframes) fn footer(
        &mut self,
        y: f64,
        title: &str,
        lines: &[&str],
        x: f64,
        maxw: f64,
    ) -> Result<(), DocError> {
        self.text(x, y, title, 14.0, None, true, false, "start", Some(maxw))?;
        self.multiline(
            x,
            y + 24.0,
            lines,
            14.0,
            Some(C_MUTED),
            false,
            21.0,
            Some(maxw),
        )
    }

    pub fn finish(&self) -> String {
        let mut out = self.parts.join("\n");
        out.push_str("\n</svg>\n");
        out
    }
}
