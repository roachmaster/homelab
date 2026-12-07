//! Sheet B problems pane and status bar group.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_problems(s: &mut Sheet, x: f64, w: f64) -> Result<(), DocError> {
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
    Ok(())
}
