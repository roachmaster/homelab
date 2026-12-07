//! Scout's asset IDs, level rules, illustrated recipe, and character showcase.
pub mod cli;
pub mod level;
mod showcase;
mod showcase_types;

pub use level::{
    body_collider, motion_timing, normalize_jump, parse_level_json, BodyCollider, LevelData,
    PatrolData, SpawnData, SurfaceData, MOTION_FRAMES,
};
pub use showcase::build_character_showcase;
pub use showcase_types::{gif_delays, CharacterShowcaseOptions, CharacterShowcaseReport};

use forge_asset_pipeline::{AtlasSpec, CookError, CookPlan, CookProfile};
use serde_json::{json, Map, Value};

pub const ATLAS_ID: &str = "scout-atlas";
pub const IMAGE_ID: &str = "scout-atlas-image";

struct ScoutCook;

pub const PLAN: CookPlan<'static> = CookPlan {
    atlas: AtlasSpec {
        id: ATLAS_ID,
        image_id: IMAGE_ID,
        scale: 4,
    },
    // This value participates in existing cache fingerprints and generation hashes.
    format_version: "forge-asset-cook-v1",
    profile: &ScoutCook,
};

impl CookProfile for ScoutCook {
    fn read_level(
        &self,
        raw: &str,
        file: &str,
        stem: &str,
    ) -> Result<Map<String, Value>, CookError> {
        let level = parse_level_json(raw, file, stem)?;
        match serde_json::to_value(level).map_err(|e| CookError::Level(e.to_string()))? {
            Value::Object(level) => Ok(level),
            _ => Err(CookError::Level("expected an authored level object".into())),
        }
    }

    fn prepare_recipe(&self, recipe: &mut Value) -> Result<Map<String, Value>, CookError> {
        let clips = recipe
            .get("clips")
            .and_then(Value::as_object)
            .ok_or_else(|| CookError::Recipe("Scout recipe: expected clips".into()))?;
        let timing = motion_timing(clips)?;
        normalize_jump(recipe)?;
        Ok(Map::from_iter([("timing".to_owned(), json!(timing))]))
    }

    fn atlas_fields(&self, atlas: &Value) -> Result<Map<String, Value>, CookError> {
        Ok(Map::from_iter([(
            "collider".to_owned(),
            json!(body_collider(atlas)?),
        )]))
    }

    fn cache_settings(&self) -> Map<String, Value> {
        Map::from_iter([("jump_root".to_owned(), json!("physics"))])
    }
}
