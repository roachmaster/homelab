//! Data-driven game asset cooking, PNG and SVG rendering, and transactional publication.
pub mod boot;
pub mod cook;
pub mod io_client;
mod model;
mod render;
mod util;

pub use boot::assembly;
pub use boot::assembly::{
    register_asset_cook, register_asset_cook_with, AssetCookConfig, AssetCookFactories,
    AssetCookFactory, AssetCookService, GenericAssetCookFactories, ASSET_COOK_BINDING,
    ASSET_COOK_GROUP,
};
pub use cook::{AssetId, AssetManifest, AtlasSpec, CookOptions, CookPlan, CookProfile, CookReport};
pub use io_client::{
    error, ports, process, AssetFsRequest, AssetFsResponse, CookError, FacadeRasterProcess,
    RasterProcRequest, RasterProcResponse, SystemAssetFs, SystemRasterProcess,
};
pub use model::{
    frame_hitboxes, frame_poses, parse_recipe_json, part_poses, recipe, visible_layers, Canvas,
    DrawOp, Frame, Hitbox, Layer, Part, PartPose, Recipe, STAGES,
};
pub use render::{
    build_illustrated_sheet_svg, export_illustrated, export_sprites, export_steps, illustrated,
    raster, Atlas, IllustratedManifest, IllustratedSvgOutput, Raster, SpriteExport, StepsExport,
};
pub use util::{
    canonical_json_bytes, canonical_png, encode_rgba_png, json_strict, parse_png_dimensions,
    parse_unique_json, png, sha256_hex, PNG_MAGIC,
};
