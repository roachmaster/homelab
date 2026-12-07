//! Static, editable design wireframe SVG builder and Inkscape PNG preview exporter
//! (port of `docs/design/forge-ide-wireframes/build_wireframes.py`).

mod canvas;
mod chrome;
mod explorer;
mod text;

pub use canvas::Sheet;
pub use text::estimate_text_width;

pub(super) use chrome::{heading, pane_header, splitter, toolbar};
pub(super) use explorer::{explorer, DECL};
pub(super) use text::fmt_num;
