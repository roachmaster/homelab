//! Static, editable design wireframe SVG builder and Inkscape PNG preview exporter
//! (port of `docs/design/forge-ide-wireframes/build_wireframes.py`).

use crate::mermaid::sha256_hex;
use crate::ports::{DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

const C_INK: &str = "#202833";
const C_MUTED: &str = "#566372";
const C_LINE: &str = "#cbd2da";
const C_BG: &str = "#f4f6f8";
const C_WHITE: &str = "#ffffff";
const C_CHROME: &str = "#e9edf1";
const C_SELECTED: &str = "#dce8f6";
const C_BLUE: &str = "#295d92";
const C_WARNING: &str = "#80591e";
const C_WARNBG: &str = "#fff3d9";
const C_GREEN: &str = "#316557";
const C_DISABLED: &str = "#7b8692";

/// Output record for one generated wireframe sheet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WireframeRecord {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub text_nodes: usize,
    pub svg_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub png_sha256: Option<String>,
}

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

fn fmt_num(v: f64) -> String {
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

    fn add(&mut self, line: String) {
        self.parts.push(line);
    }

    fn group(&mut self, name: &str) {
        self.add(format!(r#"<g id="{name}">"#));
    }

    fn end(&mut self) {
        self.add("</g>".into());
    }

    #[allow(clippy::too_many_arguments)]
    fn rect(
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
    fn line(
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
    fn text(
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
    fn multiline(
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
    fn button(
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

    fn selector(&mut self, x: f64, y: f64, w: f64, label: &str) -> Result<(), DocError> {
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

    fn chevron(&mut self, x: f64, y: f64, down: bool) {
        let (dx1, dy1, dx2, dy2) = if down { (4, 4, 4, -4) } else { (0, 8, 5, -4) };
        self.add(format!(
            r#"<path d="M{} {} l{dx1} {dy1} l{dx2} {dy2}" stroke="{C_MUTED}" stroke-width="1.5" fill="none"/>"#,
            fmt_num(x),
            fmt_num(y)
        ));
    }

    fn fileicon(&mut self, x: f64, y: f64, folder: bool) {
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

    fn num(&mut self, x: f64, y: f64, n: u32) -> Result<(), DocError> {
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

    fn footer(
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

fn heading(s: &mut Sheet, letter: &str, title: &str, subtitle: &str) -> Result<(), DocError> {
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

fn toolbar(s: &mut Sheet, x: f64, y: f64, w: f64, narrow: bool) -> Result<(), DocError> {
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

fn pane_header(s: &mut Sheet, x: f64, y: f64, w: f64, label: &str) -> Result<(), DocError> {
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

fn splitter(s: &mut Sheet, x: f64, y: f64, h: f64) {
    s.rect(x, y, 6.0, h, C_CHROME, None, 0.0, None);
    for i in 0..3 {
        let yy = y + h / 2.0 - 6.0 + (i as f64) * 5.0;
        s.line(x + 2.0, yy, x + 4.0, yy, Some(C_MUTED), 1.0, None);
    }
}

fn explorer(s: &mut Sheet, x: f64, y: f64, w: f64, h: f64, partial: bool) -> Result<(), DocError> {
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

const DECL: &[(&str, &str, &str, u32)] = &[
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

/// Build Sheet A: desktop ready wireframe (`forge-ide-workbench-desktop.svg`).
pub fn desktop_ready() -> Result<Sheet, DocError> {
    let mut s = Sheet::new(
        1440,
        1080,
        "Forge IDE workbench wireframe — ready",
        "Design-only proposed desktop workbench. Fictional structural report with Explorer, central file overview, optional Outline, Problems and status. No source editor. Numbered notes distinguish existing data from proposed interaction.",
    );
    heading(
        &mut s,
        "A",
        "A workbench, not a dashboard",
        "Desktop · complete report · neutral wireframe, not a final theme",
    )?;
    let (x, y, w) = (32.0, 112.0, 1376.0);
    toolbar(&mut s, x, y, w, false)?;
    s.rect(x, 160.0, w, 32.0, C_WHITE, Some(C_LINE), 0.0, None);
    s.text(
        48.0,
        182.0,
        "lab-example / sample-workspace / src / lib.rs",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        1392.0,
        182.0,
        "Complete report  •  8 files",
        14.0,
        Some(C_GREEN),
        false,
        false,
        "end",
        None,
    )?;
    let (by, bh) = (192.0, 542.0);
    explorer(&mut s, x, by, 270.0, bh, false)?;
    splitter(&mut s, 302.0, by, bh);
    let (cx, cw) = (308.0, 846.0);
    s.group("file-overview");
    pane_header(&mut s, cx, by, cw, "File overview   /   lib.rs")?;
    s.text(
        cx + 22.0,
        260.0,
        "lib.rs",
        22.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 22.0,
        287.0,
        "File  ·  32 lines  ·  684 bytes  ·  Content: text",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + cw - 22.0,
        260.0,
        "READ ONLY",
        12.0,
        Some(C_MUTED),
        true,
        false,
        "end",
        None,
    )?;
    s.line(cx + 22.0, 307.0, cx + cw - 22.0, 307.0, None, 1.0, None);
    s.text(
        cx + 22.0,
        334.0,
        "Declaration",
        13.0,
        Some(C_MUTED),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 418.0,
        334.0,
        "Kind",
        13.0,
        Some(C_MUTED),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 642.0,
        334.0,
        "Span",
        13.0,
        Some(C_MUTED),
        true,
        false,
        "start",
        None,
    )?;
    for (i, (name, kind, span, depth)) in DECL.iter().enumerate() {
        let yy = 348.0 + i as f64 * 28.0;
        if i == 6 {
            s.rect(cx + 10.0, yy, cw - 20.0, 28.0, C_SELECTED, None, 0.0, None);
        }
        s.text(
            cx + 22.0 + (*depth as f64) * 18.0,
            yy + 19.0,
            name,
            14.0,
            None,
            false,
            true,
            "start",
            None,
        )?;
        s.text(
            cx + 418.0,
            yy + 19.0,
            kind,
            14.0,
            Some(C_MUTED),
            false,
            false,
            "start",
            None,
        )?;
        s.text(
            cx + 642.0,
            yy + 19.0,
            span,
            13.0,
            Some(C_MUTED),
            false,
            true,
            "start",
            None,
        )?;
        s.line(
            cx + 22.0,
            yy + 28.0,
            cx + cw - 22.0,
            yy + 28.0,
            None,
            1.0,
            None,
        );
    }
    s.text(
        cx + 22.0,
        625.0,
        "Selected declaration",
        13.0,
        Some(C_MUTED),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 22.0,
        651.0,
        "Inspect for Workspace",
        17.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 22.0,
        679.0,
        "Impl target: Workspace    Trait: Inspect",
        14.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 22.0,
        701.0,
        "Unsafe: false   ·   Negative: false",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + cw - 22.0,
        722.0,
        "Spans: 1-based lines; 0-based columns; end exclusive",
        12.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )?;
    s.end();
    splitter(&mut s, 1154.0, by, bh);
    s.group("outline");
    let (ox, ow) = (1160.0, 248.0);
    s.rect(ox, by, ow, bh, C_BG, None, 0.0, None);
    pane_header(&mut s, ox, by, ow, "Outline")?;
    s.text(
        ox + 14.0,
        254.0,
        "lib.rs  /  9 declarations",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    for (i, (name, kind, _span, depth)) in DECL.iter().enumerate() {
        let yy = 270.0 + i as f64 * 30.0;
        if i == 6 {
            s.rect(ox + 4.0, yy, ow - 8.0, 30.0, C_SELECTED, None, 0.0, None);
        }
        let label = if name.chars().count() < 23 {
            (*name).to_string()
        } else {
            format!("{}…", name.chars().take(21).collect::<String>())
        };
        let glyph = match *kind {
            "module" => "M",
            "struct" => "S",
            "field" => "·",
            "trait" => "T",
            "trait method" | "impl method" => "m",
            "impl" => "I",
            _ => "f",
        };
        s.rect(
            ox + 12.0 + (*depth as f64) * 14.0,
            yy + 6.0,
            17.0,
            18.0,
            C_WHITE,
            Some(C_LINE),
            2.0,
            None,
        );
        s.text(
            ox + 20.5 + (*depth as f64) * 14.0,
            yy + 19.0,
            glyph,
            11.0,
            Some(C_MUTED),
            true,
            false,
            "middle",
            None,
        )?;
        s.text(
            ox + 36.0 + (*depth as f64) * 14.0,
            yy + 20.0,
            &label,
            14.0,
            None,
            false,
            false,
            "start",
            Some(ow - 46.0 - (*depth as f64) * 14.0),
        )?;
    }
    s.line(ox + 14.0, 562.0, ox + ow - 14.0, 562.0, None, 1.0, None);
    s.multiline(
        ox + 14.0,
        587.0,
        &[
            "Quick navigation; details",
            "stay in the main workspace.",
            "No source text is requested.",
        ],
        13.0,
        Some(C_MUTED),
        false,
        21.0,
        None,
    )?;
    s.end();
    s.group("problems");
    s.rect(x, 734.0, w, 83.0, C_WHITE, Some(C_LINE), 0.0, None);
    s.rect(x, 734.0, w, 34.0, C_BG, None, 0.0, None);
    s.line(700.0, 737.0, 740.0, 737.0, Some(C_MUTED), 2.0, None);
    s.text(
        48.0,
        757.0,
        "Problems  0   †",
        14.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        1392.0,
        757.0,
        "Collapse †  −",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )?;
    s.text(
        52.0,
        795.0,
        "No inspection diagnostics in this report. This is not a compiler or test result.",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.end();
    s.rect(x, 817.0, w, 30.0, C_CHROME, Some(C_LINE), 0.0, None);
    s.text(
        48.0,
        838.0,
        "Local host session  •  Complete report",
        13.0,
        Some(C_GREEN),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        1392.0,
        838.0,
        "lab-example / sample-workspace  ·  No file editing or execution",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )?;
    for (px, py, n) in [
        (157.0, 137.0, 1),
        (151.0, 210.0, 2),
        (580.0, 210.0, 3),
        (1261.0, 210.0, 4),
        (218.0, 751.0, 5),
    ] {
        s.num(px, py, n)?;
    }
    s.footer(
        887.0,
        "1  Compact context + one primary action",
        &[
            "Node/project choices remain configured.",
            "View options † only manages local panes.",
        ],
        32.0,
        422.0,
    )?;
    s.footer(
        887.0,
        "2  Real hierarchy; visible keyboard focus",
        &[
            "Selection uses fill; focus uses a dashed ring.",
            "Long names reveal fully on focus or hover †.",
        ],
        504.0,
        430.0,
    )?;
    s.footer(
        887.0,
        "3–4  A dominant, read-only workspace",
        &[
            "File/declaration data exists; this layout is new.",
            "Resizable / collapsible panes † need generator work.",
        ],
        976.0,
        432.0,
    )?;
    s.line(32.0, 964.0, 1408.0, 964.0, None, 1.0, None);
    s.text(
        32.0,
        991.0,
        "EXISTING CAPABILITY",
        12.0,
        Some(C_GREEN),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        209.0,
        991.0,
        "Inspect, tree selection, Rust declarations, spans, partial results, local cancel/retry.",
        14.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        32.0,
        1020.0,
        "PROPOSED INTERACTION †",
        12.0,
        Some(C_BLUE),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        235.0,
        1020.0,
        "Workbench layout, filter, view controls, pane resizing/collapse, Problems index.",
        14.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(32.0, 1050.0, "5  Problems summarizes inspection diagnostics only. Fictional paths, symbols and counts; not an implementation screenshot.", 13.0, Some(C_MUTED), false, false, "start", None)?;
    Ok(s)
}

/// Build Sheet B: desktop partial report wireframe (`forge-ide-workbench-partial.svg`).
pub fn desktop_partial() -> Result<Sheet, DocError> {
    let mut s = Sheet::new(
        1440,
        1080,
        "Forge IDE workbench wireframe — partial report",
        "Design-only desktop partial inspection. A file with unavailable Rust structure is selected. Existing diagnostic strings appear in a proposed Problems index without invented compiler severity or precise source location. Other accepted report entries remain browsable.",
    );
    heading(
        &mut s,
        "B",
        "Partial is a usable result, not success",
        "Desktop · diagnostics visible · no compiler-error or source-editor claims",
    )?;
    let (x, y, w) = (32.0, 112.0, 1376.0);
    toolbar(&mut s, x, y, w, false)?;
    s.rect(x, 160.0, w, 40.0, C_WARNBG, Some(C_LINE), 0.0, None);
    s.text(
        48.0,
        186.0,
        "!  Partial inspection — some files or Rust declarations could not be inspected.",
        14.0,
        Some(C_WARNING),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        1392.0,
        186.0,
        "Review Problems below",
        14.0,
        Some(C_WARNING),
        false,
        false,
        "end",
        None,
    )?;
    let (by, bh) = (200.0, 430.0);
    explorer(&mut s, x, by, 270.0, bh, true)?;
    splitter(&mut s, 302.0, by, bh);
    let (cx, cw) = (308.0, 846.0);
    s.group("partial-overview");
    pane_header(&mut s, cx, by, cw, "File overview   /   client.rs")?;
    s.text(
        cx + 22.0,
        268.0,
        "src / transport / client.rs",
        21.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 22.0,
        297.0,
        "File  ·  86 lines  ·  2,640 bytes  ·  Content: rust_unavailable",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.line(cx + 22.0, 320.0, cx + cw - 22.0, 320.0, None, 1.0, None);
    s.text(
        cx + 22.0,
        357.0,
        "Rust structure unavailable for this file",
        20.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.multiline(
        cx + 22.0,
        391.0,
        &[
            "The file was counted, but its Rust declarations could not be inspected.",
            "No declaration list is shown; an empty list is not proof of no symbols.",
        ],
        14.0,
        Some(C_MUTED),
        false,
        21.0,
        Some(cw - 44.0),
    )?;
    s.text(
        cx + 22.0,
        459.0,
        "Inspection diagnostic",
        14.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.rect(cx + 22.0, 476.0, cw - 44.0, 54.0, C_WARNBG, None, 0.0, None);
    s.text(
        cx + 36.0,
        508.0,
        "Rust syntax could not be parsed.",
        14.0,
        Some(C_WARNING),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 22.0,
        562.0,
        "Other files in this accepted report remain available in Explorer.",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        cx + 22.0,
        597.0,
        "Read-only structural inspection  ·  No source body or editing API",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.end();
    splitter(&mut s, 1154.0, by, bh);
    s.rect(1160.0, by, 248.0, bh, C_BG, None, 0.0, None);
    pane_header(&mut s, 1160.0, by, 248.0, "Outline")?;
    s.multiline(
        1174.0,
        277.0,
        &["No Rust outline available", "for client.rs in this report."],
        14.0,
        Some(C_MUTED),
        false,
        21.0,
        Some(220.0),
    )?;
    s.multiline(
        1174.0,
        347.0,
        &[
            "Select another Rust file",
            "or inspect again after the",
            "underlying issue is resolved.",
        ],
        13.0,
        Some(C_MUTED),
        false,
        21.0,
        Some(220.0),
    )?;
    s.rect(x, 630.0, w, 187.0, C_WHITE, Some(C_LINE), 0.0, None);
    s.rect(x, 630.0, w, 34.0, C_BG, None, 0.0, None);
    s.line(700.0, 633.0, 740.0, 633.0, Some(C_MUTED), 2.0, None);
    s.text(
        48.0,
        653.0,
        "Problems  2   †",
        14.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        1392.0,
        653.0,
        "Inspection diagnostics only    − †",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )?;
    s.text(
        50.0,
        690.0,
        "File",
        13.0,
        Some(C_MUTED),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        445.0,
        690.0,
        "Diagnostic text",
        13.0,
        Some(C_MUTED),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        1270.0,
        690.0,
        "Origin",
        13.0,
        Some(C_MUTED),
        true,
        false,
        "start",
        None,
    )?;
    s.rect(x + 4.0, 703.0, w - 8.0, 34.0, C_SELECTED, None, 0.0, None);
    s.text(
        50.0,
        726.0,
        "src/transport/client.rs",
        14.0,
        None,
        false,
        true,
        "start",
        None,
    )?;
    s.text(
        445.0,
        726.0,
        "Rust syntax could not be parsed.",
        14.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        1270.0,
        726.0,
        "Inspection",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.line(48.0, 737.0, 1392.0, 737.0, None, 1.0, None);
    s.text(
        50.0,
        763.0,
        "tests/inspection.rs",
        14.0,
        None,
        false,
        true,
        "start",
        None,
    )?;
    s.text(
        445.0,
        763.0,
        "File could not be read.",
        14.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        1270.0,
        763.0,
        "Inspection",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        50.0,
        800.0,
        "Proposed row activation selects the associated file; it does not jump into an editor.",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.rect(x, 817.0, w, 30.0, C_CHROME, Some(C_LINE), 0.0, None);
    s.text(
        48.0,
        838.0,
        "Local host session  •  Partial report  •  2 diagnostics",
        13.0,
        Some(C_WARNING),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        1392.0,
        838.0,
        "Not a build / test / type-check result",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )?;
    s.footer(
        887.0,
        "Keep accepted structure available",
        &[
            "Incomplete reports remain explicitly partial.",
            "Do not replace missing data with fake zeroes.",
        ],
        32.0,
        422.0,
    )?;
    s.footer(
        887.0,
        "Explain the selected file in place",
        &[
            "Existing content status + diagnostic strings.",
            "No invented severity or precise error location.",
        ],
        504.0,
        430.0,
    )?;
    s.footer(
        887.0,
        "Problems is a proposed local index †",
        &[
            "Aggregate diagnostics from the accepted report.",
            "Selection changes local view; no new remote call.",
        ],
        976.0,
        432.0,
    )?;
    s.line(32.0, 964.0, 1408.0, 964.0, None, 1.0, None);
    s.text(
        32.0,
        993.0,
        "EXISTING",
        12.0,
        Some(C_GREEN),
        true,
        false,
        "start",
        None,
    )?;
    s.text(123.0, 993.0, "Partial reports, content status and per-entry diagnostics. Example text and counts are fictional.", 14.0, None, false, false, "start", None)?;
    s.text(
        32.0,
        1023.0,
        "PROPOSED †",
        12.0,
        Some(C_BLUE),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        145.0,
        1023.0,
        "Workbench layout, aggregate Problems navigation, filters, view options and pane controls.",
        14.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(32.0, 1051.0, "A retry is a new inspection, not a repair action. Missing declarations are not compiler diagnostics.", 13.0, Some(C_MUTED), false, false, "start", None)?;
    Ok(s)
}

/// Build Sheet C: narrow unavailable wireframe (`forge-ide-workbench-narrow.svg`).
pub fn narrow_unavailable() -> Result<Sheet, DocError> {
    let mut s = Sheet::new(
        1000,
        1120,
        "Forge IDE workbench wireframe — narrow unavailable state",
        "Design-only compact desktop width with side panes collapsed. A failed inspection has no accepted report; recovery uses configured selection and a new Inspect request. Proposed visible pane tabs restore views. State notes show initial, loading and cancelled behavior without claiming remote cancellation.",
    );
    heading(
        &mut s,
        "C",
        "Preserve context at narrow widths",
        "Compact desktop · unavailable state · do not squeeze three columns",
    )?;
    let (x, y, w) = (32.0, 112.0, 936.0);
    toolbar(&mut s, x, y, w, true)?;
    s.rect(x, 160.0, w, 36.0, C_WHITE, Some(C_LINE), 0.0, None);
    s.text(
        48.0,
        184.0,
        "lab-example / sample-workspace",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        952.0,
        184.0,
        "Read-only inspection",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )?;
    s.rect(x, 196.0, w, 40.0, C_BG, Some(C_LINE), 0.0, None);
    s.button(44.0, 201.0, 132.0, "Explorer †", false, false, false)?;
    s.button(184.0, 201.0, 144.0, "File overview", true, false, false)?;
    s.button(336.0, 201.0, 130.0, "Outline †", false, false, false)?;
    s.text(
        952.0,
        222.0,
        "Side panes collapsed †",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )?;
    s.rect(x, 236.0, w, 370.0, C_WHITE, Some(C_LINE), 0.0, None);
    s.text(
        76.0,
        292.0,
        "Inspection unavailable",
        24.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.multiline(
        76.0,
        328.0,
        &[
            "No report was accepted for this request.",
            "Check the configured node, then try again. The UI cannot confirm",
            "remote completion if a response is missing.",
        ],
        15.0,
        Some(C_MUTED),
        false,
        24.0,
        Some(820.0),
    )?;
    s.button(76.0, 422.0, 154.0, "Retry inspection", true, false, true)?;
    s.text(
        250.0,
        442.0,
        "New request; no automatic retry loop.",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.line(76.0, 481.0, 924.0, 481.0, None, 1.0, None);
    s.text(
        76.0,
        514.0,
        "No stale tree, outline or selected-file details are shown.",
        15.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        76.0,
        547.0,
        "The current node/project selection stays visible above.",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        76.0,
        579.0,
        "No source file access, editor, terminal, Run or Debug controls.",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.rect(x, 606.0, w, 90.0, C_BG, Some(C_LINE), 0.0, None);
    s.text(
        48.0,
        633.0,
        "Problems †",
        14.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        48.0,
        668.0,
        "No inspection report available. Request failure is shown above, not as a code problem.",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.rect(x, 696.0, w, 30.0, C_CHROME, Some(C_LINE), 0.0, None);
    s.text(
        48.0,
        717.0,
        "Unavailable  •  No current report",
        13.0,
        Some(C_WARNING),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        952.0,
        717.0,
        "Local host session",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )?;
    s.text(
        32.0,
        770.0,
        "State copy for the same workspace",
        17.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    let states = [
        (
            "BEFORE FIRST INSPECT",
            "Choose an allowed node and project, then Inspect. No report yet.",
        ),
        (
            "WHILE LOADING",
            "Inspect disabled; Cancel local wait enabled. No old report presented as current.",
        ),
        (
            "AFTER LOCAL CANCEL",
            "Stopped locally. Remote work may still finish; retry creates a new request.",
        ),
    ];
    for (i, (label, detail)) in states.iter().enumerate() {
        let yy = 802.0 + i as f64 * 64.0;
        s.line(32.0, yy - 8.0, 968.0, yy - 8.0, None, 1.0, None);
        s.text(
            32.0,
            yy + 14.0,
            label,
            12.0,
            Some(C_MUTED),
            true,
            false,
            "start",
            None,
        )?;
        s.text(
            32.0,
            yy + 39.0,
            detail,
            14.0,
            None,
            false,
            false,
            "start",
            Some(936.0),
        )?;
    }
    s.line(32.0, 997.0, 968.0, 997.0, None, 1.0, None);
    s.text(
        32.0,
        1026.0,
        "EXISTING",
        12.0,
        Some(C_GREEN),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        123.0,
        1026.0,
        "Failure, loading, local cancel and retry semantics; no stale report.",
        14.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        32.0,
        1056.0,
        "PROPOSED †",
        12.0,
        Some(C_BLUE),
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        145.0,
        1056.0,
        "Single-pane switching; focus returns to its visible trigger on close.",
        14.0,
        None,
        false,
        false,
        "start",
        None,
    )?;
    s.text(32.0, 1087.0, "Design review only. No browser behavior or accessibility conformance was tested by these images.", 13.0, Some(C_MUTED), false, false, "start", None)?;
    Ok(s)
}

/// Write all 3 wireframe SVGs (and optional Inkscape 96-DPI PNG previews) through `IoClient` ports.
pub fn build_wireframes<F, P>(
    fs: &F,
    proc: &P,
    output_dir: &Path,
    render_pngs: bool,
) -> Result<Vec<WireframeRecord>, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    fs.execute(DocFsRequest::CreateDirAll(output_dir.to_path_buf()))?;
    type SheetBuilder = fn() -> Result<Sheet, DocError>;
    let specs: [(&str, SheetBuilder); 3] = [
        ("forge-ide-workbench-desktop", desktop_ready),
        ("forge-ide-workbench-partial", desktop_partial),
        ("forge-ide-workbench-narrow", narrow_unavailable),
    ];

    let mut records = Vec::new();
    for (stem, builder) in specs {
        let sheet = builder()?;
        let svg_bytes = sheet.finish().into_bytes();
        let svg_path = output_dir.join(format!("{stem}.svg"));
        fs.execute(DocFsRequest::WriteBytes {
            path: svg_path.clone(),
            bytes: svg_bytes.clone(),
        })?;

        let png_sha = if render_pngs {
            let png_path = output_dir.join(format!("{stem}.png"));
            let temp = match fs.execute(DocFsRequest::CreateTempDir {
                prefix: "forge-wireframe-render-".into(),
            })? {
                DocFsResponse::Path(p) => p,
                _ => return Err(DocError::Io("unexpected CreateTempDir response".into())),
            };
            let mut env = BTreeMap::new();
            env.insert(
                "INKSCAPE_PROFILE_DIR".into(),
                temp.to_string_lossy().into_owned(),
            );
            env.insert("XDG_CACHE_HOME".into(), temp.to_string_lossy().into_owned());
            let resp = proc.execute(DocProcRequest {
                program: "inkscape".into(),
                args: vec![
                    svg_path.to_string_lossy().into_owned(),
                    "--export-type=png".into(),
                    format!("--export-filename={}", png_path.display()),
                    "--export-dpi=96".into(),
                ],
                env_overrides: env,
            });
            let _ = fs.execute(DocFsRequest::RemoveDirAll(temp));
            let resp = resp?;
            if resp.exit_code != 0 {
                return Err(DocError::Process(format!(
                    "inkscape PNG export failed (exit {}): {}",
                    resp.exit_code,
                    resp.stderr.trim()
                )));
            }
            let png_bytes = match fs.execute(DocFsRequest::ReadBytes(png_path))? {
                DocFsResponse::Bytes(b) => b,
                _ => return Err(DocError::Io("unexpected ReadBytes response".into())),
            };
            Some(sha256_hex(&png_bytes))
        } else {
            None
        };

        records.push(WireframeRecord {
            name: stem.to_string(),
            width: sheet.w,
            height: sheet.h,
            text_nodes: sheet.text_count,
            svg_sha256: sha256_hex(&svg_bytes),
            png_sha256: png_sha,
        });
    }

    Ok(records)
}
