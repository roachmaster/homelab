//! Bounded, read-only collision queries against completed room state.

use crate::entity::{Entity, Kind, Position};
use crate::physics::{cast_room_ray, Collider, RoomRayHit, Vector, TILE};
use crate::room::RoomCollision;
use crate::{Room, Status};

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
    fn admits(self, entity: &Entity) -> bool {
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

    fn insert(&mut self, rank: (i64, u16)) {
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

impl Room {
    /// Return overlapping live entities from the last completed tick. The
    /// query uses continuous, y-down Q16 tile coordinates and ranks by
    /// squared distance between collider centers. Terrain has no entity ID.
    pub fn phantom_overlap(
        &self,
        query: Collider,
        anchor: Vector,
        filter: CollisionFilter,
    ) -> PhantomHits {
        let center = doubled_center(query, anchor);
        let mut hits = PhantomHits::default();
        for (id, shape, root) in self.collision_bodies(filter) {
            if query.overlaps(anchor, shape, root) {
                let target = doubled_center(shape, root);
                // Overlapping shapes bound the center deltas by their dimensions.
                let dx = center.0 - target.0;
                let dy = center.1 - target.1;
                hits.insert((dx * dx + dy * dy, id));
            }
        }
        hits
    }

    /// Return the nearest solid tile or filtered entity hit by this segment in
    /// continuous, y-down Q16 coordinates. Terrain, including a closed exit,
    /// occludes entities at equal or greater distance.
    pub fn cast_ray(
        &self,
        origin: Vector,
        delta: Vector,
        filter: CollisionFilter,
    ) -> Option<RoomRayHit> {
        let grid = RoomCollision {
            level: &self.level,
            closed_exit: (self.status == Status::FindKey).then(|| self.entity(self.exit).position),
        };
        cast_room_ray(&grid, origin, delta, self.collision_bodies(filter))
    }

    /// Read the IDs, colliders and origins used by this room's collision queries.
    pub fn collision_bodies(
        &self,
        filter: CollisionFilter,
    ) -> impl Iterator<Item = (u16, Collider, Vector)> + '_ {
        self.table
            .live()
            .filter(move |entity| filter.admits(entity))
            .map(|entity| {
                let (shape, root) = match (&self.character, entity.kind) {
                    (Some(character), Kind::Player) => {
                        (character.collider(), character.frame().position)
                    }
                    _ => tile_collider(entity.position),
                };
                (entity.id.0, shape, root)
            })
    }
}

pub(super) fn tile_collider(position: Position) -> (Collider, Vector) {
    (
        Collider::new(TILE / 2, TILE).expect("tile-sized collider"),
        Vector {
            x: position.x as i32 * TILE + TILE / 2,
            y: (position.y as i32 + 1) * TILE,
        },
    )
}

fn doubled_center(collider: Collider, anchor: Vector) -> (i64, i64) {
    let [left, top, right, bottom] = collider.edges();
    (
        2 * i64::from(anchor.x) + i64::from(left + right),
        2 * i64::from(anchor.y) + i64::from(top + bottom),
    )
}

#[cfg(test)]
#[path = "queries_test.rs"]
mod tests;
