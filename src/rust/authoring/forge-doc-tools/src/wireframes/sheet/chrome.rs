//! Page chrome helpers for wireframe sheets: heading, toolbar, pane header, and splitter.

use crate::ports::DocError;

use super::super::*;
use super::canvas::Sheet;

pub(in crate::wireframes) fn heading(
    s: &mut Sheet,
    letter: &str,
    title: &str,
    subtitle: &str,
) -> Result<(), DocError> {
    let w = s.w as f64;
    s.text(
        32.0,
        40.0,
        &format!("{letter} / {title}"),
        24.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        32.0,
        70.0,
        subtitle,
        15.0,
        Some(C_MUTED),
        false,
        false,
        "start",
        None,
    )?;
    s.text(
        w - 32.0,
        40.0,
        "DESIGN ONLY",
        14.0,
        Some(C_BLUE),
        true,
        false,
        "end",
        None,
    )?;
    s.text(
        w - 32.0,
        70.0,
        "Fictional sample data",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )
}

pub(in crate::wireframes) fn toolbar(
    s: &mut Sheet,
    x: f64,
    y: f64,
    w: f64,
    narrow: bool,
) -> Result<(), DocError> {
    s.group("workbench-toolbar");
    s.rect(x, y, w, 48.0, C_CHROME, Some(C_LINE), 0.0, None);
    s.text(
        x + 16.0,
        y + 30.0,
        "FORGE IDE",
        14.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    if narrow {
        s.selector(x + 130.0, y + 9.0, 170.0, "Node: lab-example")?;
        s.selector(x + 308.0, y + 9.0, 240.0, "Project: sample-workspace")?;
        s.button(x + 556.0, y + 9.0, 98.0, "Inspect", true, false, false)?;
        s.button(
            x + 662.0,
            y + 9.0,
            162.0,
            "View options †",
            false,
            false,
            false,
        )?;
    } else {
        s.selector(x + 136.0, y + 9.0, 178.0, "Node: lab-example")?;
        s.selector(x + 322.0, y + 9.0, 246.0, "Project: sample-workspace")?;
        s.button(x + 576.0, y + 9.0, 98.0, "Inspect", true, false, false)?;
        s.button(
            x + 682.0,
            y + 9.0,
            150.0,
            "Cancel local wait",
            false,
            true,
            false,
        )?;
        s.button(
            x + 850.0,
            y + 9.0,
            166.0,
            "View options †",
            false,
            false,
            false,
        )?;
        s.text(
            x + w - 16.0,
            y + 30.0,
            "Read-only structural inspection",
            14.0,
            Some(C_MUTED),
            false,
            false,
            "end",
            None,
        )?;
    }
    s.end();
    Ok(())
}

pub(in crate::wireframes) fn pane_header(
    s: &mut Sheet,
    x: f64,
    y: f64,
    w: f64,
    label: &str,
) -> Result<(), DocError> {
    s.rect(x, y, w, 34.0, C_BG, None, 0.0, None);
    s.line(x, y + 34.0, x + w, y + 34.0, None, 1.0, None);
    s.text(
        x + 14.0,
        y + 23.0,
        label,
        14.0,
        None,
        true,
        false,
        "start",
        None,
    )?;
    s.text(
        x + w - 14.0,
        y + 23.0,
        "− †",
        14.0,
        Some(C_MUTED),
        false,
        false,
        "end",
        None,
    )
}

pub(in crate::wireframes) fn splitter(s: &mut Sheet, x: f64, y: f64, h: f64) {
    s.rect(x, y, 6.0, h, C_CHROME, None, 0.0, None);
    for i in 0..3 {
        let yy = y + h / 2.0 - 6.0 + (i as f64) * 5.0;
        s.line(x + 2.0, yy, x + 4.0, yy, Some(C_MUTED), 1.0, None);
    }
}
