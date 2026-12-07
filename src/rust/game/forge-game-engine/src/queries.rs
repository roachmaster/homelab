//! Read-only queries over entity colliders selected by the game.

use crate::physics::{Collider, Vector};

pub use crate::physics::cast_room_ray as cast_ray;

const HIT_LIMIT: usize = 8;

/// Project only the selected game entities to their stable IDs and shapes.
pub fn collision_bodies<T>(
    entities: impl Iterator<Item = T>,
    accepts: impl FnMut(&T) -> bool,
    shape: impl FnMut(T) -> (u16, Collider, Vector),
) -> impl Iterator<Item = (u16, Collider, Vector)> {
    entities.filter(accepts).map(shape)
}

/// Return up to eight overlapping bodies in increasing center distance and ID.
pub fn phantom_overlap(
    query: Collider,
    anchor: Vector,
    bodies: impl IntoIterator<Item = (u16, Collider, Vector)>,
) -> PhantomHits {
    let center = doubled_center(query, anchor);
    let mut hits = PhantomHits::default();
    for (id, shape, root) in bodies {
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

fn doubled_center(collider: Collider, anchor: Vector) -> (i64, i64) {
    let [left, top, right, bottom] = collider.edges();
    (
        2 * i64::from(anchor.x) + i64::from(left + right),
        2 * i64::from(anchor.y) + i64::from(top + bottom),
    )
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
