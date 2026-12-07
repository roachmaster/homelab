//! Sheet C footer group: capability notes.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_footer(s: &mut Sheet) -> Result<(), DocError> {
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
    Ok(())
}
