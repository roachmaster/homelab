//! Authored level admission. The runtime accepts typed data after a host or
//! player adapter has decoded and verified the cooked artifact.

mod builtin;
mod spec;
#[cfg(test)]
mod tests;
mod validated;

#[cfg(test)]
pub(crate) use builtin::{GUARD, GUARD_PATROL};
pub use spec::{
    LevelError, LevelId, LevelMode, LevelSpec, PatrolSpec, SpawnKind, SpawnSpec, SurfaceSpec,
};
pub use validated::Level;
