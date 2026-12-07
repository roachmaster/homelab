//! Sheet C state-copy group.

use crate::ports::DocError;

use super::super::super::sheet::*;
use super::super::super::*;

pub(super) fn draw_states(s: &mut Sheet) -> Result<(), DocError> {
    s.text(
        32.0,
        770.0,
        "State copy for the same workspace",
        17.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    let states = [
        (
            "BEFORE FIRST INSPECT",
            "Choose an allowed node and project, then Inspect. No report yet.",
        ),
        (
            "WHILE LOADING",
            "Inspect disabled; Cancel local wait enabled. No old report presented as current.",
        ),
        (
            "AFTER LOCAL CANCEL",
            "Stopped locally. Remote work may still finish; retry creates a new request.",
        ),
    ];
    for (i, (label, detail)) in states.iter().enumerate() {
        let yy = 802.0 + i as f64 * 64.0;
        s.line(32.0, yy - 8.0, 968.0, yy - 8.0, None, 1.0, None);
        s.text(
            32.0,
            yy + 14.0,
            label,
            12.0,
            Some(C_MUTED),
            true,
            false,
            "start",
            None,
        )?;
        s.text(
            32.0,
            yy + 39.0,
            detail,
            14.0,
            None,
            false,
            false,
            "start",
            Some(936.0),
        )?;
    }
    s.line(32.0, 997.0, 968.0, 997.0, None, 1.0, None);
    Ok(())
}
