//! Desktop partial report wireframe view (Sheet B).

use crate::ports::DocError;

use super::super::sheet::*;
use super::super::*;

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
