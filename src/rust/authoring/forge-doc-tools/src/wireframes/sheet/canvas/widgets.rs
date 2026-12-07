//! Composite controls for wireframe sheets.

use crate::ports::DocError;
use crate::wireframes::{C_BLUE, C_DISABLED, C_INK, C_LINE, C_MUTED, C_WHITE};

use super::super::text::fmt_num;
use super::Sheet;

impl Sheet {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::wireframes) fn button(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
        primary: bool,
        disabled: bool,
        focus: bool,
    ) -> Result<(), DocError> {
        self.rect(
            x,
            y,
            w,
            30.0,
            if primary { C_BLUE } else { C_WHITE },
            Some(C_LINE),
            3.0,
            None,
        );
        let col = if primary {
            C_WHITE
        } else if disabled {
            C_DISABLED
        } else {
            C_INK
        };
        self.text(
            x + w / 2.0,
            y + 20.0,
            label,
            14.0,
            Some(col),
            primary,
            false,
            "middle",
            Some(w - 12.0),
        )?;
        if focus {
            self.rect(
                x - 3.0,
                y - 3.0,
                w + 6.0,
                36.0,
                "none",
                Some(C_BLUE),
                4.0,
                Some("3 2"),
            );
        }
        Ok(())
    }

    pub(in crate::wireframes) fn selector(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        label: &str,
    ) -> Result<(), DocError> {
        self.rect(x, y, w, 30.0, C_WHITE, Some(C_LINE), 3.0, None);
        self.text(
            x + 10.0,
            y + 20.0,
            label,
            14.0,
            None,
            false,
            false,
            "start",
            Some(w - 32.0),
        )?;
        self.chevron(x + w - 20.0, y + 12.0, true);
        Ok(())
    }

    pub(in crate::wireframes) fn num(&mut self, x: f64, y: f64, n: u32) -> Result<(), DocError> {
        self.add(format!(
            r#"<circle cx="{}" cy="{}" r="11" fill="{C_WHITE}" stroke="{C_BLUE}" stroke-width="1.5"/>"#,
            fmt_num(x),
            fmt_num(y)
        ));
        self.text(
            x,
            y + 4.0,
            &n.to_string(),
            12.0,
            Some(C_BLUE),
            true,
            false,
            "middle",
            None,
        )
    }

    pub(in crate::wireframes) fn footer(
        &mut self,
        y: f64,
        title: &str,
        lines: &[&str],
        x: f64,
        maxw: f64,
    ) -> Result<(), DocError> {
        self.text(x, y, title, 14.0, None, true, false, "start", Some(maxw))?;
        self.multiline(
            x,
            y + 24.0,
            lines,
            14.0,
            Some(C_MUTED),
            false,
            21.0,
            Some(maxw),
        )
    }
}
