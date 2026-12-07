//! Sheet C header group: heading, toolbar, breadcrumb, and pane tabs.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_header(s: &mut Sheet, x: f64, y: f64, w: f64) -> Result<(), DocError> {
    heading(
        s,
        "C",
        "Preserve context at narrow widths",
        "Compact desktop · unavailable state · do not squeeze three columns",
    )?;
    toolbar(s, x, y, w, true)?;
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
    Ok(())
}
