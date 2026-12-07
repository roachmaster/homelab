//! Pure-Rust deterministic PDF 1.4 document writer and SVG 1.1 `rgba(...)` normalizer
//! (zero external PDF crate dependencies).

mod document;
mod page;
mod svg;
mod text;
mod types;

pub use document::PdfDocument;
pub use page::PdfPage;
pub use svg::inkscape_compatible_svg;
pub use text::approx_width;
pub use types::{PdfFont, PdfLink, PdfMetadata, Rgb};
