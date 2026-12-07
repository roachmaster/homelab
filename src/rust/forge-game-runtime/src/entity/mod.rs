//! Fixed-capacity entity table, descriptors, and published entity views.

mod model;
mod table;
#[cfg(test)]
mod tests;

pub use model::EntityView;
pub(crate) use model::{Descriptor, Entity, EntityId, Kind, Patrol, Position};
pub(crate) use table::{Handle, Table};
