//! Sheet B outline pane group.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_outline(s: &mut Sheet, by: f64, bh: f64) -> Result<(), DocError> {
    splitter(s, 1154.0, by, bh);
    s.rect(1160.0, by, 248.0, bh, C_BG, None, 0.0, None);
    pane_header(s, 1160.0, by, 248.0, "Outline")?;
    s.multiline(
        1174.0,
        277.0,
        &["No Rust outline available", "for client.rs in this report."],
        14.0,
        Some(C_MUTED),
        false,
        21.0,
        Some(220.0),
    )?;
    s.multiline(
        1174.0,
        347.0,
        &[
            "Select another Rust file",
            "or inspect again after the",
            "underlying issue is resolved.",
        ],
        13.0,
        Some(C_MUTED),
        false,
        21.0,
        Some(220.0),
    )?;
    Ok(())
}
