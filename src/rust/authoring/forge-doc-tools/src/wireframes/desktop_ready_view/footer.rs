//! Sheet A footer group: numbered markers, note footers, and capability notes.

use crate::ports::DocError;

use super::super::sheet::*;
use super::super::*;

pub(super) fn draw_footer(s: &mut Sheet) -> Result<(), DocError> {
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
    Ok(())
}
