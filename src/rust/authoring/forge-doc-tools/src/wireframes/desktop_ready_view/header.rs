//! Sheet A header group: heading, toolbar, and breadcrumb bar.

use crate::ports::DocError;

use super::super::sheet::*;
use super::super::*;

pub(super) fn draw_header(s: &mut Sheet, x: f64, y: f64, w: f64) -> Result<(), DocError> {
    heading(
        s,
        "A",
        "A workbench, not a dashboard",
        "Desktop · complete report · neutral wireframe, not a final theme",
    )?;
    toolbar(s, x, y, w, false)?;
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
    Ok(())
}
