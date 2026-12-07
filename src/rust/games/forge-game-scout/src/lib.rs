//! The Scout game, including its levels, key and exit objectives, patrols and character clips.
//!
//! An adapter supplies elapsed microseconds and directional input edges, then
//! reads the complete room after advancing it. The simulation owns no clock,
//! display, input device, or platform resources.

#![cfg_attr(
    not(all(target_arch = "wasm32", feature = "playtest-wasm")),
    forbid(unsafe_code)
)]

mod animation;
mod entity;
mod input;
mod level;
pub use forge_game_engine::physics;

#[cfg(feature = "cook")]
pub mod cook;
#[cfg(all(target_arch = "wasm32", feature = "playtest-wasm"))]
mod playtest;
mod queries;
mod room;

#[cfg(test)]
mod game_runtime_bdd_tests;
#[cfg(test)]
mod game_runtime_component_tests;

pub use animation::{AnimationTiming, PlayerPose};
pub use entity::{EntityView, ScoutKind};
pub use level::{
    Level, LevelError, LevelId, LevelMode, LevelSpec, PatrolSpec, SpawnKind, SpawnSpec, SurfaceSpec,
};
pub use queries::{CollisionFilter, CollisionTargets, PhantomHits};
pub use room::Status as RoomStatus;
pub use room::{Action, Cell, EffectiveInput, Event, Room, Status, TraceRecord};

impl forge_game_engine::GameSimulation for Room {
    type Input = EffectiveInput;

    fn tick(&self) -> u32 {
        Room::tick(self)
    }

    fn replay_tick(&mut self, input: Self::Input) -> bool {
        Room::replay_tick(self, input)
    }
}
