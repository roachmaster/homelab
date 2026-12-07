//! Sheet A problems pane and status bar group.

use crate::ports::DocError;

use super::super::sheet::*;
use super::super::*;

pub(super) fn draw_problems(s: &mut Sheet, x: f64, w: f64) -> Result<(), DocError> {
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
    Ok(())
}
