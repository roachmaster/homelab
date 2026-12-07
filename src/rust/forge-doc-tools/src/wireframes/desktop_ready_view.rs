//! Static, editable design wireframe SVG builder and Inkscape PNG preview exporter
//! (port of `docs/design/forge-ide-wireframes/build_wireframes.py`).

mod footer;
mod header;
mod outline;
mod overview;
mod problems;
mod ready;

pub use ready::desktop_ready;
