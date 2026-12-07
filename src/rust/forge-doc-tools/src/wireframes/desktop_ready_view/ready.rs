//! Sheet A desktop ready wireframe assembly, in original drawing order.

use crate::ports::DocError;

use super::super::Sheet;

/// Build Sheet A: desktop ready wireframe (`forge-ide-workbench-desktop.svg`).
pub fn desktop_ready() -> Result<Sheet, DocError> {
    let mut s = Sheet::new(
        1440,
        1080,
        "Forge IDE workbench wireframe — ready",
        "Design-only proposed desktop workbench. Fictional structural report with Explorer, central file overview, optional Outline, Problems and status. No source editor. Numbered notes distinguish existing data from proposed interaction.",
    );
    let (x, y, w) = (32.0, 112.0, 1376.0);
    let (by, bh) = (192.0, 542.0);
    super::header::draw_header(&mut s, x, y, w)?;
    super::overview::draw_overview(&mut s, x, by, bh)?;
    super::outline::draw_outline(&mut s, by, bh)?;
    super::problems::draw_problems(&mut s, x, w)?;
    super::footer::draw_footer(&mut s)?;
    Ok(s)
}
