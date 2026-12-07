//! Game asset cooking, pixel-art rasterization, illustrated SVG atlas composition,
//! and portal character showcase generation over `forge-core` `IoClient` ports and
//! effect-free `PreparedGroup` bootstrap registration.

pub mod boot;
pub mod cook;
pub mod error;
pub mod illustrated;
pub mod json_strict;
pub mod level;
pub mod png;
pub mod ports;
pub mod process;
pub mod raster;
pub mod recipe;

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
pub use error::CookError;
pub use illustrated::{
    build_illustrated_sheet_svg, export_illustrated, IllustratedManifest, IllustratedSvgOutput,
};
pub use json_strict::{canonical_json_bytes, parse_unique_json, sha256_hex};
pub use level::{
    body_collider, motion_timing, normalize_jump, parse_level_json, BodyCollider, LevelData,
    PatrolData, SpawnData, SurfaceData, MOTION_FRAMES,
};
pub use png::{canonical_png, encode_rgba_png, parse_png_dimensions, PNG_MAGIC};
pub use ports::{
    AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse, SystemAssetFs,
};
pub use process::{FacadeRasterProcess, SystemRasterProcess};
pub use raster::{export_sprites, export_steps, Atlas, Raster, SpriteExport, StepsExport};
pub use recipe::{
    frame_hitboxes, frame_poses, parse_recipe_json, part_poses, visible_layers, Canvas, DrawOp,
    Frame, Hitbox, Layer, Part, PartPose, Recipe, STAGES,
};
