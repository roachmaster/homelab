//! Part-local SVG artwork composition and supersampled illustrated atlas export.

mod art;
mod render;
mod ribbon;
pub use ribbon::export_clip_ribbon;
mod xml;

pub(crate) use art::paint_frame;
pub(crate) use render::render_sheet;
pub use render::{build_illustrated_sheet_svg, export_illustrated};
pub(crate) use xml::{load_skin, XmlElem};
pub use xml::{IllustratedManifest, IllustratedSvgOutput};
