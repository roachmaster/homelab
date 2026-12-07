//! Scout character showcase settings and timings.
use forge_asset_pipeline::{CookError, Frame};
use std::path::PathBuf;

pub(super) const SHOWCASE_VIEWS: [&str; 4] = ["idle", "front", "back", "ladder"];
pub(super) const SHOWCASE_BG: &str = "#121721";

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
