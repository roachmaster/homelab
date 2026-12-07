//! Sheet C unavailable panel group.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_panel(s: &mut Sheet, x: f64, w: f64) -> Result<(), DocError> {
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
    Ok(())
}
