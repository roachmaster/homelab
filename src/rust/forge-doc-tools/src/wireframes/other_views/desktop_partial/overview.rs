//! Sheet B file overview group: explorer and unavailable-structure panel.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_overview(s: &mut Sheet, x: f64, by: f64, bh: f64) -> Result<(), DocError> {
    explorer(s, x, by, 270.0, bh, true)?;
    splitter(s, 302.0, by, bh);
    let (cx, cw) = (308.0, 846.0);
    s.group("partial-overview");
    pane_header(s, cx, by, cw, "File overview   /   client.rs")?;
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
    Ok(())
}
