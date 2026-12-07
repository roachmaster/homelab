//! Deterministic game mechanics in signed Q16 coordinates.
//! A title supplies its entity data, collision filters, animations and inputs.

pub mod animation;
pub mod clock;
pub mod entity;
pub mod physics;
pub mod queries;
mod util;

pub use clock::{Event, FixedClock, TickBudget, TraceRecord};
pub use entity::EntityTable;
pub use physics::CharacterTuning;
pub use util::Ring;

/// Apply an effective input to exactly one deterministic simulation tick.
/// A rejected record leaves the simulation unchanged.
pub trait GameSimulation {
    type Input: Copy;
    fn tick(&self) -> u32;
    fn replay_tick(&mut self, input: Self::Input) -> bool;
}
