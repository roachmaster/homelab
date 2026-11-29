//! Pure-Rust deterministic PDF 1.4 document writer and SVG 1.1 `rgba(...)` normalizer
//! (zero external PDF crate dependencies).

use crate::ports::DocError;
use std::fmt::Write as _;

/// RGB color in `[0.0, 1.0]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

impl Rgb {
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
    };

    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as f64 / 255.0,
            g: ((hex >> 8) & 0xff) as f64 / 255.0,
            b: (hex & 0xff) as f64 / 255.0,
        }
    }
}

/// Standard-14 PDF font face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfFont {
    Helvetica,
    HelveticaBold,
    Courier,
}

impl PdfFont {
    fn resource_name(self) -> &'static str {
        match self {
            Self::Helvetica => "F1",
            Self::HelveticaBold => "F2",
            Self::Courier => "F3",
        }
    }
}

/// Link annotation attached to a page.
#[derive(Clone, Debug)]
pub enum PdfLink {
    Uri { rect: [f64; 4], url: String },
    Internal { rect: [f64; 4], target_key: String },
}

/// Document metadata dictionary entries.
#[derive(Clone, Debug, Default)]
pub struct PdfMetadata {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    pub creator: String,
    pub creation_date: String,
    pub mod_date: String,
}

/// One PDF page under construction.
#[derive(Clone, Debug)]
pub struct PdfPage {
    pub key: String,
    pub outline_title: String,
    pub width: f64,
    pub height: f64,
    stream: String,
    links: Vec<PdfLink>,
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

fn pdf_escape_string(text: &str) -> String {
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

/// Complete PDF 1.4 document builder.
#[derive(Clone, Debug, Default)]
pub struct PdfDocument {
    pub metadata: PdfMetadata,
    pub pages: Vec<PdfPage>,
}

impl PdfDocument {
    pub fn new(metadata: PdfMetadata) -> Self {
        Self {
            metadata,
            pages: Vec::new(),
        }
    }

    pub fn add_page(&mut self, page: PdfPage) {
        self.pages.push(page);
    }

    /// Serialize to deterministic PDF 1.4 bytes with valid xref table, outlines, and link annotations.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut objects: Vec<String> = Vec::new();
        let alloc = |objs: &mut Vec<String>, body: String| -> usize {
            objs.push(body);
            objs.len()
        };

        // Reserve fixed object numbers:
        // 1: Catalog, 2: Pages, 3: F1 Helvetica, 4: F2 Helvetica-Bold, 5: F3 Courier, 6: Info, 7: Outlines
        let catalog_id = alloc(&mut objects, String::new());
        let pages_id = alloc(&mut objects, String::new());
        let f1_id = alloc(
            &mut objects,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        );
        let f2_id = alloc(
            &mut objects,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".into(),
        );
        let f3_id = alloc(
            &mut objects,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".into(),
        );
        let info_id = alloc(
            &mut objects,
            format!(
                "<< /Title ({}) /Author ({}) /Subject ({}) /Keywords ({}) /Creator ({}) /CreationDate ({}) /ModDate ({}) >>",
                pdf_escape_string(&self.metadata.title),
                pdf_escape_string(&self.metadata.author),
                pdf_escape_string(&self.metadata.subject),
                pdf_escape_string(&self.metadata.keywords),
                pdf_escape_string(&self.metadata.creator),
                pdf_escape_string(&self.metadata.creation_date),
                pdf_escape_string(&self.metadata.mod_date),
            ),
        );
        let outlines_id = alloc(&mut objects, String::new());

        // Pre-allocate page IDs so internal GoTo links can reference any page forward/backward.
        let mut page_ids = Vec::with_capacity(self.pages.len());
        let mut key_to_page_id = std::collections::BTreeMap::new();
        for page in &self.pages {
            let pid = alloc(&mut objects, String::new());
            page_ids.push(pid);
            key_to_page_id.insert(page.key.clone(), pid);
        }

        // Build content streams, link annotations, and outline items.
        let mut outline_ids = Vec::with_capacity(self.pages.len());
        for (idx, page) in self.pages.iter().enumerate() {
            let pid = page_ids[idx];
            let stream_bytes = page.stream.as_bytes();
            let content_id = alloc(
                &mut objects,
                format!(
                    "<< /Length {} >>\nstream\n{}\nendstream",
                    stream_bytes.len(),
                    page.stream
                ),
            );

            let mut annot_ids = Vec::new();
            for link in &page.links {
                let body = match link {
                    PdfLink::Uri { rect, url } => format!(
                        "<< /Type /Annot /Subtype /Link /Rect [{:.2} {:.2} {:.2} {:.2}] /Border [0 0 0] /A << /S /URI /URI ({}) >> >>",
                        rect[0], rect[1], rect[2], rect[3], pdf_escape_string(url)
                    ),
                    PdfLink::Internal { rect, target_key } => {
                        let target_pid = key_to_page_id.get(target_key).copied().unwrap_or(pid);
                        format!(
                            "<< /Type /Annot /Subtype /Link /Rect [{:.2} {:.2} {:.2} {:.2}] /Border [0 0 0] /Dest [{target_pid} 0 R /Fit] >>",
                            rect[0], rect[1], rect[2], rect[3]
                        )
                    }
                };
                annot_ids.push(alloc(&mut objects, body));
            }

            let annots_part = if annot_ids.is_empty() {
                String::new()
            } else {
                let refs: Vec<String> = annot_ids.iter().map(|id| format!("{id} 0 R")).collect();
                format!(" /Annots [{}]", refs.join(" "))
            };
            objects[pid - 1] = format!(
                "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources << /Font << /F1 {f1_id} 0 R /F2 {f2_id} 0 R /F3 {f3_id} 0 R >> >> /Contents {content_id} 0 R{annots_part} >>",
                page.width, page.height
            );

            let oid = alloc(&mut objects, String::new());
            outline_ids.push(oid);
        }

        for (idx, &oid) in outline_ids.iter().enumerate() {
            let pid = page_ids[idx];
            let title = pdf_escape_string(&self.pages[idx].outline_title);
            let prev = if idx > 0 {
                format!(" /Prev {} 0 R", outline_ids[idx - 1])
            } else {
                String::new()
            };
            let next = if idx + 1 < outline_ids.len() {
                format!(" /Next {} 0 R", outline_ids[idx + 1])
            } else {
                String::new()
            };
            objects[oid - 1] = format!(
                "<< /Title ({title}) /Parent {outlines_id} 0 R /Dest [{pid} 0 R /Fit]{prev}{next} >>"
            );
        }

        if let (Some(&first), Some(&last)) = (outline_ids.first(), outline_ids.last()) {
            objects[outlines_id - 1] = format!(
                "<< /Type /Outlines /First {first} 0 R /Last {last} 0 R /Count {} >>",
                outline_ids.len()
            );
        } else {
            objects[outlines_id - 1] = "<< /Type /Outlines /Count 0 >>".into();
        }

        let kids: Vec<String> = page_ids.iter().map(|id| format!("{id} 0 R")).collect();
        objects[pages_id - 1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            page_ids.len()
        );
        objects[catalog_id - 1] = format!(
            "<< /Type /Catalog /Pages {pages_id} 0 R /Outlines {outlines_id} 0 R /PageMode /UseOutlines >>"
        );

        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
        let mut offsets = vec![0usize];
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            let obj_str = format!("{} 0 obj\n{body}\nendobj\n", i + 1);
            out.extend_from_slice(obj_str.as_bytes());
        }
        let xref_offset = out.len();
        let xref_header = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        out.extend_from_slice(xref_header.as_bytes());
        for off in &offsets[1..] {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        let trailer = format!(
            "trailer\n<< /Size {} /Root {catalog_id} 0 R /Info {info_id} 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            objects.len() + 1
        );
        out.extend_from_slice(trailer.as_bytes());
        out
    }
}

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
mod tests {
    use super::*;

    #[test]
    fn normalizes_rgba_paint_attributes_and_rejects_invalid_alpha() {
        let svg = r#"<rect fill="rgba(18, 35, 49, 0.5)" stroke="rgba(0,0,0,1)"/>"#;
        let out = inkscape_compatible_svg(svg).unwrap();
        assert!(out.contains(r##"fill="#122331" fill-opacity="0.500000""##));
        assert!(out.contains(r##"stroke="#000000" stroke-opacity="1.000000""##));
        assert!(inkscape_compatible_svg(r#"<rect fill="rgba(300,0,0,0.5)"/>"#).is_err());
        assert!(inkscape_compatible_svg(r#"<rect fill="rgba(0,0,0,1.5)"/>"#).is_err());
    }
}
