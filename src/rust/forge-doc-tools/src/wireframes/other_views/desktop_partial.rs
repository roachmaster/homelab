//! Desktop partial report wireframe view (Sheet B).

use crate::ports::DocError;

use super::super::Sheet;

mod footer;
mod header;
mod outline;
mod overview;
mod problems;

/// Build Sheet B: desktop partial report wireframe (`forge-ide-workbench-partial.svg`).
pub fn desktop_partial() -> Result<Sheet, DocError> {
    let mut s = Sheet::new(
        1440,
        1080,
        "Forge IDE workbench wireframe — partial report",
        "Design-only desktop partial inspection. A file with unavailable Rust structure is selected. Existing diagnostic strings appear in a proposed Problems index without invented compiler severity or precise source location. Other accepted report entries remain browsable.",
    );
    let (x, y, w) = (32.0, 112.0, 1376.0);
    header::draw_header(&mut s, x, y, w)?;
    let (by, bh) = (200.0, 430.0);
    overview::draw_overview(&mut s, x, by, bh)?;
    outline::draw_outline(&mut s, by, bh)?;
    problems::draw_problems(&mut s, x, w)?;
    footer::draw_footer(&mut s)?;
    Ok(s)
}
