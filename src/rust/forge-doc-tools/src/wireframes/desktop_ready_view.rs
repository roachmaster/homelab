//! Static, editable design wireframe SVG builder and Inkscape PNG preview exporter
//! (port of `docs/design/forge-ide-wireframes/build_wireframes.py`).

use crate::ports::DocError;

use super::sheet::*;
use super::*;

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
