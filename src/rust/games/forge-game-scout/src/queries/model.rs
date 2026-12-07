//! Filter and bounded hit-collection types for room collision queries.

use crate::entity::{Entity, Kind};

pub use forge_game_engine::queries::PhantomHits;

/// Select the entity groups a room collision query can report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CollisionTargets {
    Characters,
    Triggers,
    AllEntities,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CollisionFilter {
    pub targets: CollisionTargets,
    /// Omit the stable ID of the body issuing the query when applicable.
    pub exclude: Option<u16>,
}

impl CollisionFilter {
    pub(super) fn admits(self, entity: &Entity) -> bool {
        self.exclude != Some(entity.id.0)
            && match self.targets {
                CollisionTargets::Characters => matches!(entity.kind, Kind::Player | Kind::Guard),
                CollisionTargets::Triggers => matches!(entity.kind, Kind::Key | Kind::Exit),
                CollisionTargets::AllEntities => true,
            }
    }
}
