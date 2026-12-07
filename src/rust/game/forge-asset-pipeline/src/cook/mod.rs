//! Asset plans, authoring inputs and content-addressed publication.
mod atlas;
pub mod fs_ops;
mod plan;
mod types;
pub use atlas::cook_assets;
pub use plan::{AssetId, AssetManifest, AtlasSpec, CookPlan, CookProfile};
pub use types::{CookOptions, CookReport};
