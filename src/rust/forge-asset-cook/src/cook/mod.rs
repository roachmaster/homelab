//! Game asset cooker (`cook.py`) and Scout character showcase exporter (`build_assets.py`).

mod atlas;
mod fs_ops;
mod showcase;
mod types;

pub use atlas::cook_assets;
pub use showcase::build_character_showcase;
pub use types::{
    gif_delays, CharacterShowcaseOptions, CharacterShowcaseReport, CookOptions, CookReport,
    ATLAS_ID, ATLAS_PATH, ATLAS_SCALE, IMAGE_ID, IMAGE_PATH,
};
