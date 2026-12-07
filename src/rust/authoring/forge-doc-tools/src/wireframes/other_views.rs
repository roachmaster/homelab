//! Static, editable design wireframe SVG builder and Inkscape PNG preview exporter
//! (port of `docs/design/forge-ide-wireframes/build_wireframes.py`).

mod desktop_partial;
#[path = "other_views/narrow_unavailable/mod.rs"]
mod narrow_unavailable;

pub use desktop_partial::desktop_partial;
pub use narrow_unavailable::narrow_unavailable;
