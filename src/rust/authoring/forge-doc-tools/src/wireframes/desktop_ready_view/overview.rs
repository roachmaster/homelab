//! Sheet A file overview group: explorer, declaration table, and selected declaration.

use crate::ports::DocError;

use super::super::sheet::*;
use super::super::*;

pub(super) fn draw_overview(s: &mut Sheet, x: f64, by: f64, bh: f64) -> Result<(), DocError> {
    explorer(s, x, by, 270.0, bh, false)?;
    splitter(s, 302.0, by, bh);
    let (cx, cw) = (308.0, 846.0);
    s.group("file-overview");
    pane_header(s, cx, by, cw, "File overview   /   lib.rs")?;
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
    Ok(())
}
