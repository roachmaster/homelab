//! Pure authored asset domain models, strict validators, and pose/motion contracts
//! for `forge-asset-cook`.

pub mod level;
pub mod recipe;

pub use level::{
    body_collider, motion_timing, normalize_jump, parse_level_json, BodyCollider, LevelData,
    PatrolData, SpawnData, SurfaceData, MOTION_FRAMES,
};
pub use recipe::{
    frame_hitboxes, frame_poses, parse_recipe_json, part_poses, visible_layers, Canvas, DrawOp,
    Frame, Hitbox, Layer, Part, PartPose, Recipe, STAGES,
};
