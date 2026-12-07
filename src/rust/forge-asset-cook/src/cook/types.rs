//! Shared options, reports, constants, and GIF timing helpers for asset cooking.

use crate::error::CookError;
use crate::recipe::Frame;
use std::path::PathBuf;

pub const ATLAS_ID: &str = "scout-atlas";
pub const IMAGE_ID: &str = "scout-atlas-image";
pub const ATLAS_PATH: &str = "atlas/manifest.json";
pub const IMAGE_PATH: &str = "atlas/sheet.png";
pub const ATLAS_SCALE: u32 = 4;
pub(super) const SHOWCASE_VIEWS: [&str; 4] = ["idle", "front", "back", "ladder"];
pub(super) const SHOWCASE_BG: &str = "#121721";
pub(super) const COOKER_FORMAT_VERSION: &str = "forge-asset-cook-v1";

/// Options for one `cook_assets` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookOptions {
    pub out_dir: PathBuf,
    pub levels_dir: PathBuf,
    pub recipe_path: PathBuf,
    pub skin_path: PathBuf,
    pub archive_dir: Option<PathBuf>,
    pub clean: bool,
}

/// Summary of a completed `cook_assets` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookReport {
    pub entry_count: usize,
    pub generation_id: String,
    pub reused_atlas: bool,
}

/// Options for `build_character_showcase` (replaces `build_assets.py`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterShowcaseOptions {
    pub repo_root: PathBuf,
    pub examples_dir: PathBuf,
    pub output_dir: PathBuf,
}

/// Summary of a completed `build_character_showcase` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterShowcaseReport {
    pub clip_count: usize,
    pub frame_count: usize,
}

/// Compute cumulative centisecond GIF delays matching `build_assets.py:gif_delays`.
pub fn gif_delays(frames: &[Frame]) -> Result<Vec<i32>, CookError> {
    let mut elapsed: i32 = 0;
    let mut previous: i32 = 0;
    let mut delays = Vec::with_capacity(frames.len());
    for frame in frames {
        elapsed += frame.duration_ms;
        let rounded = (elapsed + 5) / 10;
        let delay = rounded - previous;
        if delay < 1 {
            return Err(CookError::Recipe(
                "GIF frame delay must be at least 1 centisecond".into(),
            ));
        }
        delays.push(delay);
        previous = rounded;
    }
    Ok(delays)
}
