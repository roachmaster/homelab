//! Static, editable design wireframe SVG builder and Inkscape PNG preview exporter
//! (port of `docs/design/forge-ide-wireframes/build_wireframes.py`).

use crate::ports::DocError;

use super::sheet::*;
use super::*;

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
