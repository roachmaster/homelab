//! Sheet B header group: heading, toolbar, and partial-report banner.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_header(s: &mut Sheet, x: f64, y: f64, w: f64) -> Result<(), DocError> {
    heading(
        s,
        "B",
        "Partial is a usable result, not success",
        "Desktop · diagnostics visible · no compiler-error or source-editor claims",
    )?;
    toolbar(s, x, y, w, false)?;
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
    Ok(())
}
