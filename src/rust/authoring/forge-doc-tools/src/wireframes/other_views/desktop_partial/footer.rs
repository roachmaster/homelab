//! Sheet B footer group: note footers and capability notes.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_footer(s: &mut Sheet) -> Result<(), DocError> {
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
    Ok(())
}
