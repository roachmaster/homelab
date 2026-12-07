//! Primitive shape drawing for wireframe sheets.

use crate::wireframes::{C_LINE, C_MUTED};

use super::Sheet;
use super::super::text::fmt_num;

impl Sheet {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::wireframes) fn rect(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        fill: &str,
        stroke: Option<&str>,
        r: f64,
        dash: Option<&str>,
    ) {
        let mut line = format!(
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{fill}""#,
            fmt_num(x),
            fmt_num(y),
            fmt_num(w),
            fmt_num(h),
            fmt_num(r)
        );
        if let Some(st) = stroke {
            line.push_str(&format!(r#" stroke="{st}""#));
        }
        if let Some(d) = dash {
            line.push_str(&format!(r#" stroke-dasharray="{d}""#));
        }
        line.push_str("/>");
        self.add(line);
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::wireframes) fn line(
        &mut self,
        x: f64,
        y: f64,
        x2: f64,
        y2: f64,
        color: Option<&str>,
        width: f64,
        dash: Option<&str>,
    ) {
        let col = color.unwrap_or(C_LINE);
        let mut s = format!(
            r#"<path d="M{} {} L{} {}" fill="none" stroke="{col}" stroke-width="{}""#,
            fmt_num(x),
            fmt_num(y),
            fmt_num(x2),
            fmt_num(y2),
            fmt_num(width)
        );
        if let Some(d) = dash {
            s.push_str(&format!(r#" stroke-dasharray="{d}""#));
        }
        s.push_str("/>");
        self.add(s);
    }

    pub(in crate::wireframes) fn chevron(&mut self, x: f64, y: f64, down: bool) {
        let (dx1, dy1, dx2, dy2) = if down { (4, 4, 4, -4) } else { (0, 8, 5, -4) };
        self.add(format!(
            r#"<path d="M{} {} l{dx1} {dy1} l{dx2} {dy2}" stroke="{C_MUTED}" stroke-width="1.5" fill="none"/>"#,
            fmt_num(x),
            fmt_num(y)
        ));
    }

    pub(in crate::wireframes) fn fileicon(&mut self, x: f64, y: f64, folder: bool) {
        if folder {
            self.add(format!(
                r#"<path d="M{} {} h5 l2 2 h8 v10 h-15 z" fill="none" stroke="{C_MUTED}" stroke-width="1.2"/>"#,
                fmt_num(x),
                fmt_num(y + 3.0)
            ));
        } else {
            self.add(format!(
                r#"<path d="M{} {} h8 l4 4 v12 h-12 z M{} {} v4 h4" fill="none" stroke="{C_MUTED}" stroke-width="1.2"/>"#,
                fmt_num(x + 2.0),
                fmt_num(y + 1.0),
                fmt_num(x + 10.0),
                fmt_num(y + 1.0)
            ));
        }
    }
}
