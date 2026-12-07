//! Wireframe sheet state and SVG document lifecycle.

use crate::wireframes::C_WHITE;

use super::super::text::xml_escape;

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

    pub fn finish(&self) -> String {
        let mut out = self.parts.join("\n");
        out.push_str("\n</svg>\n");
        out
    }
}
