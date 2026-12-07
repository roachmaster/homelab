//! Sheet C problems strip and status bar group.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_problems(s: &mut Sheet, x: f64, w: f64) -> Result<(), DocError> {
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
    Ok(())
}
