//! Read-only overlap and raycast queries over completed room state.

use super::{CollisionFilter, PhantomHits};
use crate::entity::{Kind, Position};
use crate::physics::{Collider, RoomRayHit, Vector, TILE};
use crate::room::RoomCollision;
use crate::{Room, Status};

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
        forge_game_engine::queries::phantom_overlap(query, anchor, self.collision_bodies(filter))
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
        forge_game_engine::queries::cast_ray(&grid, origin, delta, self.collision_bodies(filter))
    }

    /// Read the IDs, colliders and origins used by this room's collision queries.
    pub fn collision_bodies(
        &self,
        filter: CollisionFilter,
    ) -> impl Iterator<Item = (u16, Collider, Vector)> + '_ {
        forge_game_engine::queries::collision_bodies(
            self.table.live(),
            move |entity| filter.admits(entity),
            |entity| {
                let (shape, root) = match (&self.character, entity.kind) {
                    (Some(character), Kind::Player) => {
                        (character.collider(), character.frame().position)
                    }
                    _ => tile_collider(entity.position),
                };
                (entity.id.0, shape, root)
            },
        )
    }
}

pub(crate) fn tile_collider(position: Position) -> (Collider, Vector) {
    (
        Collider::new(TILE / 2, TILE).expect("tile-sized collider"),
        Vector {
            x: position.x as i32 * TILE + TILE / 2,
            y: (position.y as i32 + 1) * TILE,
        },
    )
}
