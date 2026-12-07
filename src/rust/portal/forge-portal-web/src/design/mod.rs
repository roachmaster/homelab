//! Rust declarations for the portal's reference and prototype pages.

#[macro_use]
mod dom;
mod markup;

mod agent_autonomy;
mod characters;
mod coding_agents;
mod content_identity;
mod dispatch;
mod docs;
mod feedback_loop;
mod forge_providers;
mod forge_workers;
mod game_asset_pipeline;
pub mod game_engine;
mod game_physics;
mod history;
mod home;
mod implementation;
mod landing;
mod mail;
mod page;
pub mod playtest;
#[cfg(feature = "playtest-mount")]
pub mod playtest_asset_worker;
#[cfg(feature = "playtest-mount")]
pub mod playtest_browser;
mod previous_chats;
mod wireframes;
mod workspace;

use dom::{render, render_element, text, Attribute, Icon, Node, Tag};
pub use page::{
    characters_stylesheet, docs_stylesheet, home_stylesheet, index_stylesheet, DesignPage,
};
