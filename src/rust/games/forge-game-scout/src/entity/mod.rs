//! Fixed-capacity entity table, descriptors, and published entity views.

mod model;
mod table;
#[cfg(test)]
mod tests;

pub(crate) use model::{Descriptor, Entity, EntityId, Kind, Patrol, Position};
pub use model::{EntityView, ScoutKind};
pub(crate) use table::{Handle, Table};
