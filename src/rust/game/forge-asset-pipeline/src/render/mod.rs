//! Pixel-art software rasterization and illustrated SVG atlas rendering for `forge-asset-pipeline`.

pub mod illustrated;
pub mod raster;

pub use illustrated::{
    build_illustrated_sheet_svg, export_illustrated, IllustratedManifest, IllustratedSvgOutput,
};
pub use raster::{export_sprites, export_steps, Atlas, Raster, SpriteExport, StepsExport};
