//! Deterministic, fixed-step tile collision for the side-view character.

mod character;
mod geometry;
mod sweep;
#[cfg(test)]
mod tests;

pub use character::{
    Character, CharacterTuning, Horizontal, MotionFrame, MotionInput, MotionPhase,
};
pub use geometry::{Collider, Contact, Contacts, Normal, TileGrid, Vector, TILE};
pub use sweep::cast_room_ray;
pub use sweep::{cast_ray, sweep_tiles, RayHit, RayTarget, RoomRayHit, SweepHit};
