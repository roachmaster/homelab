//! Filter and bounded hit-collection types for room collision queries.

use crate::entity::{Entity, Kind};

const HIT_LIMIT: usize = 8;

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

/// The nearest eight matching entities in distance and then stable ID order.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PhantomHits {
    ranks: [(i64, u16); HIT_LIMIT],
    len: usize,
    dropped: u32,
}

impl PhantomHits {
    pub fn ids(&self) -> impl ExactSizeIterator<Item = u16> + '_ {
        self.ranks[..self.len].iter().map(|&(_, id)| id)
    }

    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    pub(super) fn insert(&mut self, rank: (i64, u16)) {
        let index = self.ranks[..self.len].partition_point(|&hit| hit < rank);
        if self.len == HIT_LIMIT {
            self.dropped += 1;
        } else {
            self.len += 1;
        }
        if index < HIT_LIMIT {
            self.ranks.copy_within(index..self.len - 1, index + 1);
            self.ranks[index] = rank;
        }
    }
}
