//! Bounded, read-only collision queries against completed room state.

mod collision;
mod model;
#[cfg(test)]
mod tests;

pub(crate) use collision::tile_collider;
pub use model::{CollisionFilter, CollisionTargets, PhantomHits};
