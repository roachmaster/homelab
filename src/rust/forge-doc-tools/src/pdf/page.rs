use std::fmt::Write as _;

use super::text::{approx_width, pdf_escape_string};
use super::types::{PdfFont, PdfLink, Rgb};

/// One PDF page under construction.
#[derive(Clone, Debug)]
pub struct PdfPage {
    pub key: String,
    pub outline_title: String,
    pub width: f64,
    pub height: f64,
    pub(super) stream: String,
    pub(super) links: Vec<PdfLink>,
}

impl PdfPage {
    pub fn new(
        key: impl Into<String>,
        outline_title: impl Into<String>,
        width: f64,
        height: f64,
    ) -> Self {
        Self {
            key: key.into(),
            outline_title: outline_title.into(),
            width,
            height,
            stream: String::new(),
            links: Vec::new(),
        }
    }

    pub fn set_fill_color(&mut self, c: Rgb) {
        let _ = writeln!(self.stream, "{:.4} {:.4} {:.4} rg", c.r, c.g, c.b);
    }

    pub fn fill_rect(&mut self, x: f64, y: f64, w: f64, h: f64, fill: Rgb) {
        self.set_fill_color(fill);
        let _ = writeln!(self.stream, "{x:.2} {y:.2} {w:.2} {h:.2} re f");
    }

    pub fn fill_round_rect(&mut self, x: f64, y: f64, w: f64, h: f64, r: f64, fill: Rgb) {
        let r = r.min(w / 2.0).min(h / 2.0);
        let k = r * 0.552_284_75;
        self.set_fill_color(fill);
        let _ = writeln!(
            self.stream,
            "{:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
             {:.2} {:.2} l {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
             {:.2} {:.2} l {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
             {:.2} {:.2} l {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c h f",
            x + r,
            y,
            x + w - r,
            y,
            x + w - r + k,
            y,
            x + w,
            y + r - k,
            x + w,
            y + r,
            x + w,
            y + h - r,
            x + w,
            y + h - r + k,
            x + w - r + k,
            y + h,
            x + w - r,
            y + h,
            x + r,
            y + h,
            x + r - k,
            y + h,
            x,
            y + h - r + k,
            x,
            y + h - r,
            x,
            y + r,
            x,
            y + r - k,
            x + r - k,
            y,
            x + r,
            y
        );
    }

    pub fn draw_text(&mut self, x: f64, y: f64, text: &str, font: PdfFont, size: f64, color: Rgb) {
        self.set_fill_color(color);
        let escaped = pdf_escape_string(text);
        let _ = writeln!(
            self.stream,
            "BT /{} {size:.2} Tf 1 0 0 1 {x:.2} {y:.2} Tm ({escaped}) Tj ET",
            font.resource_name()
        );
    }

    pub fn draw_right_text(
        &mut self,
        right_x: f64,
        y: f64,
        text: &str,
        font: PdfFont,
        size: f64,
        color: Rgb,
    ) {
        let w = approx_width(text, font, size);
        self.draw_text(right_x - w, y, text, font, size, color);
    }

    pub fn draw_link_uri(
        &mut self,
        title: &str,
        url: &str,
        x: f64,
        y: f64,
        size: f64,
        color: Rgb,
    ) -> f64 {
        self.draw_text(x, y, title, PdfFont::Helvetica, size, color);
        let tw = approx_width(title, PdfFont::Helvetica, size);
        self.links.push(PdfLink::Uri {
            rect: [x, y - 2.0, x + tw, y + size + 2.0],
            url: url.to_string(),
        });
        tw
    }

    pub fn add_internal_link(&mut self, target_key: &str, rect: [f64; 4]) {
        self.links.push(PdfLink::Internal {
            rect,
            target_key: target_key.to_string(),
        });
    }

    /// Word-wrap a paragraph supporting simple `<b>...</b>` stripping and `<br/>` line breaks.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_paragraph(
        &mut self,
        text: &str,
        x: f64,
        top: f64,
        width: f64,
        size: f64,
        leading: f64,
        color: Rgb,
        bold: bool,
    ) -> f64 {
        let font = if bold {
            PdfFont::HelveticaBold
        } else {
            PdfFont::Helvetica
        };
        let cleaned = text.replace("<b>", "").replace("</b>", "");
        let mut lines: Vec<String> = Vec::new();
        for segment in cleaned.split("<br/>") {
            let trimmed = segment.trim();
            if trimmed.is_empty() {
                lines.push(String::new());
                continue;
            }
            let mut cur = String::new();
            for word in trimmed.split_whitespace() {
                let candidate = if cur.is_empty() {
                    word.to_string()
                } else {
                    format!("{cur} {word}")
                };
                if !cur.is_empty() && approx_width(&candidate, font, size) > width {
                    lines.push(std::mem::take(&mut cur));
                    cur.push_str(word);
                } else {
                    cur = candidate;
                }
            }
            if !cur.is_empty() {
                lines.push(cur);
            }
        }
        for (idx, line) in lines.iter().enumerate() {
            if !line.is_empty() {
                let y = top - size - (idx as f64) * leading;
                self.draw_text(x, y, line, font, size, color);
            }
        }
        lines.len() as f64 * leading
    }
}
