//! Sheet A outline pane group.

use crate::ports::DocError;

use super::super::sheet::*;
use super::super::*;

pub(super) fn draw_outline(s: &mut Sheet, by: f64, bh: f64) -> Result<(), DocError> {
    splitter(s, 1154.0, by, bh);
    s.group("outline");
    let (ox, ow) = (1160.0, 248.0);
    s.rect(ox, by, ow, bh, C_BG, None, 0.0, None);
    pane_header(s, ox, by, ow, "Outline")?;
    s.text(
        ox + 14.0,
        254.0,
        "lib.rs  /  9 declarations",
        13.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    for (i, (name, kind, _span, depth)) in DECL.iter().enumerate() {
        let yy = 270.0 + i as f64 * 30.0;
        if i == 6 {
            s.rect(ox + 4.0, yy, ow - 8.0, 30.0, C_SELECTED, None, 0.0, None);
        }
        let label = if name.chars().count() < 23 {
            (*name).to_string()
        } else {
            format!("{}…", name.chars().take(21).collect::<String>())
        };
        let glyph = match *kind {
            "module" => "M",
            "struct" => "S",
            "field" => "·",
            "trait" => "T",
            "trait method" | "impl method" => "m",
            "impl" => "I",
            _ => "f",
        };
        s.rect(
            ox + 12.0 + (*depth as f64) * 14.0,
            yy + 6.0,
            17.0,
            18.0,
            C_WHITE,
            Some(C_LINE),
            2.0,
            None,
        );
        s.text(
            ox + 20.5 + (*depth as f64) * 14.0,
            yy + 19.0,
            glyph,
            11.0,
            Some(C_MUTED),
            true,
            false,
            "middle",
            None,
        )?;
        s.text(
            ox + 36.0 + (*depth as f64) * 14.0,
            yy + 20.0,
            &label,
            14.0,
            None,
            false,
            false,
            "start",
            Some(ow - 46.0 - (*depth as f64) * 14.0),
        )?;
    }
    s.line(ox + 14.0, 562.0, ox + ow - 14.0, 562.0, None, 1.0, None);
    s.multiline(
        ox + 14.0,
        587.0,
        &[
            "Quick navigation; details",
            "stay in the main workspace.",
            "No source text is requested.",
        ],
        13.0,
        Some(C_MUTED),
        false,
        21.0,
        None,
    )?;
    s.end();
    Ok(())
}
