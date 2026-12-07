//! Narrow unavailable wireframe view (Sheet C).

use crate::ports::DocError;

use super::super::sheet::*;
use super::super::*;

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
