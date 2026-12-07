//! Fixed-step room simulation state, stepping, and public observation types.

mod model;
mod simulation;
mod state;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use model::INPUT_CHANNEL;
pub use model::{Action, Cell, EffectiveInput, Event, Status, TraceRecord};
pub use state::Room;
pub(crate) use state::RoomCollision;
