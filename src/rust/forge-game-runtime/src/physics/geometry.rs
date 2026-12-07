//! Core fixed-point geometry, tile-grid contracts, colliders, and contacts.

/// One tile in signed Q16 units. X increases rightward and Y downward.
pub const TILE: i32 = 65_536;
pub(super) const MAX_GRID: u32 = 64;
const MAX_BODY_SIZE: i32 = 4 * TILE;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Vector {
    pub x: i32,
    pub y: i32,
}

/// The solver treats the exterior perimeter as solid and never calls a grid
/// with coordinates outside the declared dimensions.
pub trait TileGrid {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn is_solid(&self, x: u32, y: u32) -> bool;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Collider {
    pub(super) bounds: Bounds,
}

impl Collider {
    /// Forms a centered foot-anchored collider.
    pub fn new(half_width: i32, height: i32) -> Option<Self> {
        Self::from_edges(
            half_width.checked_neg()?,
            height.checked_neg()?,
            half_width,
            0,
        )
    }

    /// Forms an AABB using cooked offsets relative to the authored pivot.
    pub fn from_edges(left: i32, top: i32, right: i32, bottom: i32) -> Option<Self> {
        if ![left, top, right, bottom]
            .into_iter()
            .all(|edge| (-MAX_BODY_SIZE..=MAX_BODY_SIZE).contains(&edge))
            || !(1..=MAX_BODY_SIZE).contains(&(right - left))
            || !(1..=MAX_BODY_SIZE).contains(&(bottom - top))
        {
            return None;
        }
        Some(Self {
            bounds: Bounds {
                left,
                top,
                right,
                bottom,
            },
        })
    }

    pub fn edges(self) -> [i32; 4] {
        [
            self.bounds.left,
            self.bounds.top,
            self.bounds.right,
            self.bounds.bottom,
        ]
    }

    /// Tests positive-area overlap. Touching faces do not trigger an overlap.
    pub fn overlaps(self, root: Vector, other: Self, other_root: Vector) -> bool {
        let Some(bounds) = self.bounds.at(root) else {
            return false;
        };
        other
            .bounds
            .at(other_root)
            .is_some_and(|target| bounds.overlaps(target))
    }
}

impl Default for Collider {
    fn default() -> Self {
        Self::from_edges(-TILE / 4, -TILE * 3 / 4, TILE / 4, 0).expect("default collider fits")
    }
}

/// Outward normal on the surface encountered by the moving body.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Normal {
    Left = 1,
    Right = 2,
    Up = 3,
    Down = 4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Contact {
    pub tile_x: i32,
    pub tile_y: i32,
    pub normal: Normal,
    /// Fraction of the candidate movement in Q16. The endpoint is 65,536.
    pub time_of_impact: u32,
    /// Speed into the plane along its normal, in Q16 per tick.
    pub impact_speed: i32,
    /// Q16 depth if the query began embedded.
    pub penetration: i32,
    /// Tick of the contact's first occurrence on this character.
    /// Read-only queries have no tick and return zero.
    pub first_seen_tick: u32,
}

impl Contact {
    fn same_surface(self, prior: Option<Self>) -> bool {
        prior.is_some_and(|prior| {
            (self.tile_x, self.tile_y, self.normal) == (prior.tile_x, prior.tile_y, prior.normal)
        })
    }

    pub(super) fn observe(mut self, prior: Option<Self>, tick: u32) -> Self {
        self.first_seen_tick = prior
            .filter(|_| self.same_surface(prior))
            .map_or(tick, |contact| contact.first_seen_tick);
        self
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Contacts {
    pub ground: Option<Contact>,
    pub head: Option<Contact>,
    pub wall: Option<Contact>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Bounds {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) right: i32,
    pub(super) bottom: i32,
}

impl Bounds {
    pub(super) fn at(self, root: Vector) -> Option<Self> {
        Some(Self {
            left: self.left.checked_add(root.x)?,
            top: self.top.checked_add(root.y)?,
            right: self.right.checked_add(root.x)?,
            bottom: self.bottom.checked_add(root.y)?,
        })
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        self.left < other.right
            && self.right > other.left
            && self.top < other.bottom
            && self.bottom > other.top
    }

    pub(super) fn tile(x: i32, y: i32) -> Self {
        Self {
            left: x * TILE,
            top: y * TILE,
            right: (x + 1) * TILE,
            bottom: (y + 1) * TILE,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Dimensions {
    pub(super) width: i32,
    pub(super) height: i32,
}

impl Dimensions {
    pub(super) fn read(grid: &impl TileGrid) -> Option<Self> {
        let (width, height) = (grid.width(), grid.height());
        ((1..=MAX_GRID).contains(&width) && (1..=MAX_GRID).contains(&height)).then_some(Self {
            width: width as i32,
            height: height as i32,
        })
    }

    pub(super) fn contains(self, bounds: Bounds) -> bool {
        bounds.left >= 0
            && bounds.top >= 0
            && bounds.right <= self.width * TILE
            && bounds.bottom <= self.height * TILE
    }

    pub(super) fn solid(self, grid: &impl TileGrid, x: i32, y: i32) -> bool {
        !(0..self.width).contains(&x)
            || !(0..self.height).contains(&y)
            || grid.is_solid(x as u32, y as u32)
    }

    pub(super) fn tiles(self, bounds: Bounds) -> impl Iterator<Item = (i32, i32)> {
        // Include the previous cell at an aligned leading edge so contacts
        // exactly at the beginning or end of the motion are observable.
        let x_range = (bounds.left.div_euclid(TILE) - 1).max(-1)
            ..=bounds.right.div_euclid(TILE).min(self.width);
        let y_range = (bounds.top.div_euclid(TILE) - 1).max(-1)
            ..=bounds.bottom.div_euclid(TILE).min(self.height);
        y_range.flat_map(move |y| x_range.clone().map(move |x| (x, y)))
    }
}

pub(super) fn overlaps_terrain(grid: &impl TileGrid, size: Dimensions, bounds: Bounds) -> bool {
    size.tiles(bounds)
        .any(|(x, y)| size.solid(grid, x, y) && bounds.overlaps(Bounds::tile(x, y)))
}
