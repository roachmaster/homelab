//! Swept AABB and ray queries against tile grids and entity colliders.

use std::cmp::Ordering;

use super::geometry::{
    Bounds, Collider, Contact, Dimensions, Normal, TileGrid, Vector, MAX_GRID, TILE,
};

const MAX_DISPLACEMENT: i32 = MAX_GRID as i32 * TILE;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SweepHit {
    pub position: Vector,
    pub contact: Contact,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RayHit {
    pub point: Vector,
    pub distance: i32,
    pub contact: Contact,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RayTarget {
    Tile { x: i32, y: i32 },
    Entity(u16),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RoomRayHit {
    pub point: Vector,
    /// Q16 Euclidean distance from the start to the reported hit.
    pub distance: i32,
    pub normal: Normal,
    pub target: RayTarget,
}

/// Cast a bounded AABB over a full motion, even when both endpoints are clear.
/// Ties choose row then column, and X before Y within a tile.
pub fn sweep_tiles(
    grid: &impl TileGrid,
    root: Vector,
    collider: Collider,
    delta: Vector,
) -> Option<SweepHit> {
    sweep(grid, root, collider.bounds, delta, false).map(|hit| hit.public(root, delta))
}

/// Walk the same tile entry planes as the swept AABB using a point shape.
/// Distance is the Q16 Euclidean distance from the start to the reported hit.
pub fn cast_ray(grid: &impl TileGrid, origin: Vector, delta: Vector) -> Option<RayHit> {
    let hit = sweep(grid, origin, Bounds::default(), delta, true)?.public(origin, delta);
    let point = if hit.contact.penetration == 0 {
        hit.position
    } else {
        origin
    };
    Some(RayHit {
        point,
        distance: ray_distance(origin, point),
        contact: hit.contact,
    })
}

pub fn cast_room_ray(
    grid: &impl TileGrid,
    origin: Vector,
    delta: Vector,
    bodies: impl Iterator<Item = (u16, Collider, Vector)>,
) -> Option<RoomRayHit> {
    let size = Dimensions::read(grid)?;
    let point = Bounds::default().at(origin)?;
    let swept = bounded_sweep(size, point, delta)?;
    let tile = sweep_tiles_in(grid, size, point, swept, delta, true).map(|hit| {
        (
            hit.plane,
            RayTarget::Tile {
                x: hit.tile_x,
                y: hit.tile_y,
            },
        )
    });
    let (plane, target) = tile
        .into_iter()
        .chain(bodies.filter_map(|(id, collider, root)| {
            let plane = PlaneHit::against(point, collider.bounds.at(root)?, delta, true)?;
            Some((plane, RayTarget::Entity(id)))
        }))
        .min_by(|(a, target_a), (b, target_b)| {
            a.fraction
                .compare(b.fraction)
                .then_with(|| target_a.cmp(target_b))
        })?;
    let point = plane.position(origin, delta);
    Some(RoomRayHit {
        point,
        distance: ray_distance(origin, point),
        normal: plane.normal,
        target,
    })
}

fn ray_distance(origin: Vector, point: Vector) -> i32 {
    let x = i64::from(point.x - origin.x);
    let y = i64::from(point.y - origin.y);
    ((x * x + y * y) as u64).isqrt() as i32
}

#[derive(Clone, Copy)]
struct Ratio {
    num: i64,
    den: i64,
}

impl Ratio {
    const ZERO: Self = Self { num: 0, den: 1 };
    const ONE: Self = Self { num: 1, den: 1 };

    fn new(num: i32, den: i32) -> Self {
        Self {
            num: i64::from(num),
            den: i64::from(den),
        }
    }

    fn compare(self, other: Self) -> Ordering {
        (self.num * other.den).cmp(&(other.num * self.den))
    }

    fn scale(self, delta: i32) -> i32 {
        (i64::from(delta) * self.num / self.den) as i32
    }
}

#[derive(Clone, Copy)]
struct PlaneHit {
    fraction: Ratio,
    normal: Normal,
    penetration: i32,
}

impl PlaneHit {
    fn axis(
        min: i32,
        max: i32,
        low: i32,
        high: i32,
        delta: i32,
        point: bool,
        normals: [Normal; 2],
    ) -> Option<(Self, Ratio)> {
        let (entry, exit, normal) = match delta.cmp(&0) {
            Ordering::Greater => (
                Ratio::new(low - max, delta),
                Ratio::new(high - min, delta),
                normals[0],
            ),
            Ordering::Less => (
                Ratio::new(min - high, -delta),
                Ratio::new(max - low, -delta),
                normals[1],
            ),
            Ordering::Equal if min < high && max > low || point && low <= min && min <= high => {
                (Ratio::new(-2, 1), Ratio::new(2, 1), normals[0])
            }
            Ordering::Equal => return None,
        };
        Some((
            Self {
                fraction: entry,
                normal,
                penetration: 0,
            },
            exit,
        ))
    }

    fn against(bounds: Bounds, obstacle: Bounds, delta: Vector, point: bool) -> Option<Self> {
        if bounds.overlaps(obstacle) {
            let candidates = [
                (bounds.right - obstacle.left, Normal::Left),
                (obstacle.right - bounds.left, Normal::Right),
                (bounds.bottom - obstacle.top, Normal::Up),
                (obstacle.bottom - bounds.top, Normal::Down),
            ];
            let (penetration, normal) = candidates.into_iter().min_by_key(|&(depth, _)| depth)?;
            return Some(Self {
                fraction: Ratio::ZERO,
                normal,
                penetration,
            });
        }
        let (x, x_exit) = Self::axis(
            bounds.left,
            bounds.right,
            obstacle.left,
            obstacle.right,
            delta.x,
            point,
            [Normal::Left, Normal::Right],
        )?;
        let (y, y_exit) = Self::axis(
            bounds.top,
            bounds.bottom,
            obstacle.top,
            obstacle.bottom,
            delta.y,
            point,
            [Normal::Up, Normal::Down],
        )?;
        let entry = if x.fraction.compare(y.fraction).is_lt() {
            y
        } else {
            x
        };
        (entry.fraction.compare(Ratio::ZERO).is_ge()
            && entry.fraction.compare(Ratio::ONE).is_le()
            && entry.fraction.compare(x_exit).is_le()
            && entry.fraction.compare(y_exit).is_le())
        .then_some(entry)
    }

    fn position(self, origin: Vector, delta: Vector) -> Vector {
        Vector {
            x: origin.x + self.fraction.scale(delta.x),
            y: origin.y + self.fraction.scale(delta.y),
        }
    }
}

struct TileHit {
    plane: PlaneHit,
    tile_x: i32,
    tile_y: i32,
}

impl TileHit {
    fn public(self, origin: Vector, delta: Vector) -> SweepHit {
        let plane = self.plane;
        let mut position = plane.position(origin, delta);
        let impact_speed = match plane.normal {
            Normal::Left => {
                position.x -= plane.penetration;
                delta.x.max(0)
            }
            Normal::Right => {
                position.x += plane.penetration;
                (-delta.x).max(0)
            }
            Normal::Up => {
                position.y -= plane.penetration;
                delta.y.max(0)
            }
            Normal::Down => {
                position.y += plane.penetration;
                (-delta.y).max(0)
            }
        };
        SweepHit {
            position,
            contact: Contact {
                tile_x: self.tile_x,
                tile_y: self.tile_y,
                normal: plane.normal,
                time_of_impact: plane.fraction.scale(TILE) as u32,
                impact_speed,
                penetration: plane.penetration,
                first_seen_tick: 0,
            },
        }
    }
}

fn sweep(
    grid: &impl TileGrid,
    origin: Vector,
    shape: Bounds,
    delta: Vector,
    point: bool,
) -> Option<TileHit> {
    let size = Dimensions::read(grid)?;
    let bounds = shape.at(origin)?;
    let swept = bounded_sweep(size, bounds, delta)?;
    sweep_tiles_in(grid, size, bounds, swept, delta, point)
}

fn bounded_sweep(size: Dimensions, bounds: Bounds, delta: Vector) -> Option<Bounds> {
    if delta == Vector::default()
        || ![
            -MAX_DISPLACEMENT..=MAX_DISPLACEMENT,
            -MAX_DISPLACEMENT..=MAX_DISPLACEMENT,
        ]
        .into_iter()
        .zip([delta.x, delta.y])
        .all(|(range, value)| range.contains(&value))
        || bounds.left < -TILE
        || bounds.top < -TILE
        || bounds.right > (size.width + 1) * TILE
        || bounds.bottom > (size.height + 1) * TILE
    {
        return None;
    }
    Some(Bounds {
        left: bounds.left + delta.x.min(0),
        top: bounds.top + delta.y.min(0),
        right: bounds.right + delta.x.max(0),
        bottom: bounds.bottom + delta.y.max(0),
    })
}

fn sweep_tiles_in(
    grid: &impl TileGrid,
    size: Dimensions,
    bounds: Bounds,
    swept: Bounds,
    delta: Vector,
    point: bool,
) -> Option<TileHit> {
    size.tiles(swept)
        .filter(|&(x, y)| size.solid(grid, x, y))
        .filter_map(|(x, y)| {
            PlaneHit::against(bounds, Bounds::tile(x, y), delta, point).map(|plane| TileHit {
                plane,
                tile_x: x,
                tile_y: y,
            })
        })
        .min_by(|a, b| {
            a.plane
                .fraction
                .compare(b.plane.fraction)
                .then_with(|| (a.tile_y, a.tile_x).cmp(&(b.tile_y, b.tile_x)))
        })
}
