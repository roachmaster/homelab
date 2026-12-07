//! Sheet C orchestrator: narrow unavailable wireframe assembly, in original drawing order.

use crate::ports::DocError;

use super::super::super::Sheet;

use super::{footer, header, panel, problems, states};

/// Build Sheet C: narrow unavailable wireframe (`forge-ide-workbench-narrow.svg`).
pub fn narrow_unavailable() -> Result<Sheet, DocError> {
    let mut s = Sheet::new(
        1000,
        1120,
        "Forge IDE workbench wireframe — narrow unavailable state",
        "Design-only compact desktop width with side panes collapsed. A failed inspection has no accepted report; recovery uses configured selection and a new Inspect request. Proposed visible pane tabs restore views. State notes show initial, loading and cancelled behavior without claiming remote cancellation.",
    );
    let (x, y, w) = (32.0, 112.0, 936.0);
    header::draw_header(&mut s, x, y, w)?;
    panel::draw_panel(&mut s, x, w)?;
    problems::draw_problems(&mut s, x, w)?;
    states::draw_states(&mut s)?;
    footer::draw_footer(&mut s)?;
    Ok(s)
}
