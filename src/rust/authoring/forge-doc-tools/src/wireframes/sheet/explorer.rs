//! Explorer pane and declaration table for wireframe sheets.

use crate::ports::DocError;

use super::super::*;
use super::canvas::Sheet;
use super::chrome::pane_header;

pub(in crate::wireframes) fn explorer(
    s: &mut Sheet,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    partial: bool,
) -> Result<(), DocError> {
    s.group("explorer");
    s.rect(x, y, w, h, C_BG, None, 0.0, None);
    pane_header(s, x, y, w, "Explorer")?;
    s.rect(
        x + 12.0,
        y + 46.0,
        w - 24.0,
        30.0,
        C_WHITE,
        Some(C_LINE),
        3.0,
        None,
    );
    s.text(
        x + 23.0,
        y + 66.0,
        "Filter entry names… †",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;

    let rows: [(&str, u32, bool, bool); 12] = [
        ("sample-workspace", 0, true, false),
        ("Cargo.toml", 1, false, false),
        ("README.md", 1, false, false),
        ("src", 1, true, false),
        ("lib.rs", 2, false, !partial),
        ("model.rs", 2, false, false),
        ("remote_project_reg…", 2, false, false),
        ("transport", 2, true, false),
        ("mod.rs", 3, false, false),
        ("client.rs", 3, false, partial),
        ("tests", 1, true, false),
        ("inspection.rs", 2, false, false),
    ];
    let ry = y + 88.0;
    for (i, (name, depth, folder, selected)) in rows.iter().enumerate() {
        let yy = ry + i as f64 * 28.0;
        if *selected {
            s.rect(x + 4.0, yy, w - 8.0, 28.0, C_SELECTED, None, 0.0, None);
        }
        let xx = x + 12.0 + (*depth as f64) * 16.0;
        if *folder {
            s.chevron(xx, yy + 11.0, true);
        }
        s.fileicon(xx + 14.0, yy + 5.0, *folder);
        s.text(
            xx + 37.0,
            yy + 20.0,
            name,
            14.0,
            None,
            *folder,
            false,
            "start",
            Some(w - (xx - x) - 41.0),
        )?;
        if partial && (*name == "client.rs" || *name == "inspection.rs") {
            s.text(
                x + w - 16.0,
                yy + 20.0,
                "!",
                14.0,
                Some(C_WARNING),
                true,
                false,
                "end",
                None,
            )?;
        }
        if !partial && *name == "model.rs" {
            s.rect(
                x + 6.0,
                yy + 2.0,
                w - 12.0,
                24.0,
                "none",
                Some(C_BLUE),
                2.0,
                Some("3 2"),
            );
        }
    }
    s.line(
        x + 45.0,
        ry + 28.0,
        x + 45.0,
        ry + 12.0 * 28.0 - 6.0,
        None,
        1.0,
        None,
    );
    s.line(
        x + 61.0,
        ry + 4.0 * 28.0,
        x + 61.0,
        ry + 10.0 * 28.0 - 6.0,
        None,
        1.0,
        None,
    );
    if !partial {
        s.line(
            x + 12.0,
            y + h - 62.0,
            x + w - 12.0,
            y + h - 62.0,
            None,
            1.0,
            None,
        );
        s.multiline(
            x + 14.0,
            y + h - 39.0,
            &["Focused: model.rs", "Selected: src/lib.rs"],
            13.0,
            Some(C_MUTED),
            false,
            19.0,
            None,
        )?;
    }
    s.end();
    Ok(())
}

pub(in crate::wireframes) const DECL: &[(&str, &str, &str, u32)] = &[
    ("model", "module", "3:0–3:10", 0),
    ("transport", "module", "4:0–4:14", 0),
    ("Workspace", "struct", "7:0–10:1", 0),
    ("root", "field", "8:4–8:16", 1),
    ("Inspect", "trait", "13:0–15:1", 0),
    ("inspect", "trait method", "14:4–14:22", 1),
    ("Inspect for Workspace", "impl", "18:0–24:1", 0),
    ("inspect", "impl method", "19:4–23:5", 1),
    ("open_workspace", "function", "27:0–31:1", 0),
];
