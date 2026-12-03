//! Static, editable design wireframe SVG builder and Inkscape PNG preview exporter
//! (port of `docs/design/forge-ide-wireframes/build_wireframes.py`).

use crate::ports::DocError;

use super::*;

fn xml_escape(text: &str) -> String {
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

    pub(super) fn add(&mut self, line: String) {
        self.parts.push(line);
    }

    pub(super) fn group(&mut self, name: &str) {
        self.add(format!(r#"<g id="{name}">"#));
    }

    pub(super) fn end(&mut self) {
        self.add("</g>".into());
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn rect(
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
    pub(super) fn line(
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
    pub(super) fn text(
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
    pub(super) fn multiline(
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
    pub(super) fn button(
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

    pub(super) fn selector(&mut self, x: f64, y: f64, w: f64, label: &str) -> Result<(), DocError> {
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

    pub(super) fn chevron(&mut self, x: f64, y: f64, down: bool) {
        let (dx1, dy1, dx2, dy2) = if down { (4, 4, 4, -4) } else { (0, 8, 5, -4) };
        self.add(format!(
            r#"<path d="M{} {} l{dx1} {dy1} l{dx2} {dy2}" stroke="{C_MUTED}" stroke-width="1.5" fill="none"/>"#,
            fmt_num(x),
            fmt_num(y)
        ));
    }

    pub(super) fn fileicon(&mut self, x: f64, y: f64, folder: bool) {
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

    pub(super) fn num(&mut self, x: f64, y: f64, n: u32) -> Result<(), DocError> {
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

    pub(super) fn footer(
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

pub(super) fn heading(
    s: &mut Sheet,
    letter: &str,
    title: &str,
    subtitle: &str,
) -> Result<(), DocError> {
    let w = s.w as f64;
    s.text(
        32.0,
        40.0,
        &format!("{letter} / {title}"),
        24.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        32.0,
        70.0,
        subtitle,
        15.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        w - 32.0,
        40.0,
        "DESIGN ONLY",
        14.0,
        Some(C_BLUE),
        true,
        false,
        "end",
        None,
    )?;
    s.text(
        w - 32.0,
        70.0,
        "Fictional sample data",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )
}

pub(super) fn toolbar(s: &mut Sheet, x: f64, y: f64, w: f64, narrow: bool) -> Result<(), DocError> {
    s.group("workbench-toolbar");
    s.rect(x, y, w, 48.0, C_CHROME, Some(C_LINE), 0.0, None);
    s.text(
        x + 16.0,
        y + 30.0,
        "FORGE IDE",
        14.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    if narrow {
        s.selector(x + 130.0, y + 9.0, 170.0, "Node: lab-example")?;
        s.selector(x + 308.0, y + 9.0, 240.0, "Project: sample-workspace")?;
        s.button(x + 556.0, y + 9.0, 98.0, "Inspect", true, false, false)?;
        s.button(
            x + 662.0,
            y + 9.0,
            162.0,
            "View options †",
            false,
            false,
            false,
        )?;
    } else {
        s.selector(x + 136.0, y + 9.0, 178.0, "Node: lab-example")?;
        s.selector(x + 322.0, y + 9.0, 246.0, "Project: sample-workspace")?;
        s.button(x + 576.0, y + 9.0, 98.0, "Inspect", true, false, false)?;
        s.button(
            x + 682.0,
            y + 9.0,
            150.0,
            "Cancel local wait",
            false,
            true,
            false,
        )?;
        s.button(
            x + 850.0,
            y + 9.0,
            166.0,
            "View options †",
            false,
            false,
            false,
        )?;
        s.text(
            x + w - 16.0,
            y + 30.0,
            "Read-only structural inspection",
            14.0,
            Some(C_MUTED),
            false,
            false,
            "end",
            None,
        )?;
    }
    s.end();
    Ok(())
}

pub(super) fn pane_header(
    s: &mut Sheet,
    x: f64,
    y: f64,
    w: f64,
    label: &str,
) -> Result<(), DocError> {
    s.rect(x, y, w, 34.0, C_BG, None, 0.0, None);
    s.line(x, y + 34.0, x + w, y + 34.0, None, 1.0, None);
    s.text(
        x + 14.0,
        y + 23.0,
        label,
        14.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        x + w - 14.0,
        y + 23.0,
        "− †",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )
}

pub(super) fn splitter(s: &mut Sheet, x: f64, y: f64, h: f64) {
    s.rect(x, y, 6.0, h, C_CHROME, None, 0.0, None);
    for i in 0..3 {
        let yy = y + h / 2.0 - 6.0 + (i as f64) * 5.0;
        s.line(x + 2.0, yy, x + 4.0, yy, Some(C_MUTED), 1.0, None);
    }
}

pub(super) fn explorer(
    s: &mut Sheet,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    partial: bool,
) -> Result<(), DocError> {
    s.group("explorer");
    s.rect(x, y, w, h, C_BG, None, 0.0, None);
    pane_header(s, x, y, w, "Explorer")?;
    s.rect(
        x + 12.0,
        y + 46.0,
        w - 24.0,
        30.0,
        C_WHITE,
        Some(C_LINE),
        3.0,
        None,
    );
    s.text(
        x + 23.0,
        y + 66.0,
        "Filter entry names… †",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;

    let rows: [(&str, u32, bool, bool); 12] = [
        ("sample-workspace", 0, true, false),
        ("Cargo.toml", 1, false, false),
        ("README.md", 1, false, false),
        ("src", 1, true, false),
        ("lib.rs", 2, false, !partial),
        ("model.rs", 2, false, false),
        ("remote_project_reg…", 2, false, false),
        ("transport", 2, true, false),
        ("mod.rs", 3, false, false),
        ("client.rs", 3, false, partial),
        ("tests", 1, true, false),
        ("inspection.rs", 2, false, false),
    ];
    let ry = y + 88.0;
    for (i, (name, depth, folder, selected)) in rows.iter().enumerate() {
        let yy = ry + i as f64 * 28.0;
        if *selected {
            s.rect(x + 4.0, yy, w - 8.0, 28.0, C_SELECTED, None, 0.0, None);
        }
        let xx = x + 12.0 + (*depth as f64) * 16.0;
        if *folder {
            s.chevron(xx, yy + 11.0, true);
        }
        s.fileicon(xx + 14.0, yy + 5.0, *folder);
        s.text(
            xx + 37.0,
            yy + 20.0,
            name,
            14.0,
            None,
            *folder,
            false,
            "start",
            Some(w - (xx - x) - 41.0),
        )?;
        if partial && (*name == "client.rs" || *name == "inspection.rs") {
            s.text(
                x + w - 16.0,
                yy + 20.0,
                "!",
                14.0,
                Some(C_WARNING),
                true,
                false,
                "end",
                None,
            )?;
        }
        if !partial && *name == "model.rs" {
            s.rect(
                x + 6.0,
                yy + 2.0,
                w - 12.0,
                24.0,
                "none",
                Some(C_BLUE),
                2.0,
                Some("3 2"),
            );
        }
    }
    s.line(
        x + 45.0,
        ry + 28.0,
        x + 45.0,
        ry + 12.0 * 28.0 - 6.0,
        None,
        1.0,
        None,
    );
    s.line(
        x + 61.0,
        ry + 4.0 * 28.0,
        x + 61.0,
        ry + 10.0 * 28.0 - 6.0,
        None,
        1.0,
        None,
    );
    if !partial {
        s.line(
            x + 12.0,
            y + h - 62.0,
            x + w - 12.0,
            y + h - 62.0,
            None,
            1.0,
            None,
        );
        s.multiline(
            x + 14.0,
            y + h - 39.0,
            &["Focused: model.rs", "Selected: src/lib.rs"],
            13.0,
            Some(C_MUTED),
            false,
            19.0,
            None,
        )?;
    }
    s.end();
    Ok(())
}

pub(super) const DECL: &[(&str, &str, &str, u32)] = &[
    ("model", "module", "3:0–3:10", 0),
    ("transport", "module", "4:0–4:14", 0),
    ("Workspace", "struct", "7:0–10:1", 0),
    ("root", "field", "8:4–8:16", 1),
    ("Inspect", "trait", "13:0–15:1", 0),
    ("inspect", "trait method", "14:4–14:22", 1),
    ("Inspect for Workspace", "impl", "18:0–24:1", 0),
    ("inspect", "impl method", "19:4–23:5", 1),
    ("open_workspace", "function", "27:0–31:1", 0),
];
