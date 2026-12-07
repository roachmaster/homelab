//! Game asset cooking, pixel-art rasterization, illustrated SVG atlas composition,
//! and portal character showcase generation over `forge-core` `IoClient` ports and
//! effect-free `PreparedGroup` bootstrap registration.

pub mod boot;
pub mod cook;
pub mod illustrated;
pub mod io_client;
mod model;
pub mod raster;
mod util;

pub use boot::assembly;
pub use boot::assembly::{
    register_asset_cook, register_asset_cook_with, AssetCookConfig, AssetCookFactories,
    AssetCookFactory, AssetCookService, GenericAssetCookFactories, ASSET_COOK_BINDING,
    ASSET_COOK_GROUP,
};
pub use cook::{
    build_character_showcase, cook_assets, gif_delays, CharacterShowcaseOptions,
    CharacterShowcaseReport, CookOptions, CookReport, ATLAS_ID, ATLAS_PATH, ATLAS_SCALE, IMAGE_ID,
    IMAGE_PATH,
};
pub use illustrated::{
    build_illustrated_sheet_svg, export_illustrated, IllustratedManifest, IllustratedSvgOutput,
};
pub use io_client::{
    error, ports, process, AssetFsRequest, AssetFsResponse, CookError, FacadeRasterProcess,
    RasterProcRequest, RasterProcResponse, SystemAssetFs, SystemRasterProcess,
};
pub use model::{
    body_collider, frame_hitboxes, frame_poses, level, motion_timing, normalize_jump,
    parse_level_json, parse_recipe_json, part_poses, recipe, visible_layers, BodyCollider, Canvas,
    DrawOp, Frame, Hitbox, Layer, LevelData, Part, PartPose, PatrolData, Recipe, SpawnData,
    SurfaceData, MOTION_FRAMES, STAGES,
};
pub use raster::{export_sprites, export_steps, Atlas, Raster, SpriteExport, StepsExport};
pub use util::{
    canonical_json_bytes, canonical_png, encode_rgba_png, json_strict, parse_png_dimensions,
    parse_unique_json, png, sha256_hex, PNG_MAGIC,
};
