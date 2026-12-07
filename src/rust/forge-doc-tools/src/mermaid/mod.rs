//! Mermaid SVG rendering, XML safety validation, and hash manifest checking.

mod hash;
mod render;
mod sources;
mod svg;
mod types;

pub use sources::{EXPECTED_RENDERER, MERMAID_SOURCES};
pub use types::{
    MermaidDiagramRecord, MermaidManifest, MermaidRenderOptions, MermaidRenderReport,
    MermaidRendererMeta,
};
pub use hash::sha256_hex;
pub use svg::validate_svg_bytes;
pub use render::render_mermaid;
