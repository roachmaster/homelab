//! Entity descriptors, grid coordinates, patrol bounds, and published views.

use crate::{Action, Level};

const TILE_SCALE: i32 = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Position {
    pub(crate) x: u32,
    pub(crate) y: u32,
}

impl Position {
    pub(crate) fn next(self, action: Action) -> Option<Self> {
        let (dx, dy) = match action {
            Action::Up => (0, -1),
            Action::Down => (0, 1),
            Action::Left => (-1, 0),
            Action::Right => (1, 0),
            Action::Jump => return None,
        };
        Some(Self {
            x: self.x.checked_add_signed(dx)?,
            y: self.y.checked_add_signed(dy)?,
        })
    }

    pub(crate) fn world_y(self, height: u32) -> u32 {
        height - 1 - self.y
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EntityId(pub(crate) u16);

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScoutKind {
    Player = 1,
    Key = 2,
    Exit = 3,
    Guard = 4,
}

pub(crate) use ScoutKind as Kind;

#[derive(Clone, Copy)]
pub(crate) struct Descriptor {
    pub(crate) id: EntityId,
    pub(crate) kind: Kind,
    pub(crate) spawn: Position,
    pub(crate) patrol: Option<Patrol>,
}

#[derive(Clone, Copy)]
pub(crate) struct Patrol {
    pub(crate) first_x: u32,
    pub(crate) last_x: u32,
    pub(crate) period_ticks: u32,
}

impl Patrol {
    pub(super) fn is_valid_for(self, level: &Level, spawn: Position) -> bool {
        self.first_x < self.last_x
            && self.last_x < level.width
            && (self.first_x..=self.last_x).contains(&spawn.x)
            && self.period_ticks != 0
            && (self.first_x..=self.last_x).all(|x| !level.solid(Position { x, y: spawn.y }))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Entity {
    pub(crate) id: EntityId,
    pub(crate) kind: Kind,
    pub(crate) position: Position,
    previous: Position,
    pub(crate) facing: Action,
    pub(crate) state: u8,
    pub(crate) patrol: Option<Patrol>,
}

impl Entity {
    pub(super) fn new(descriptor: Descriptor) -> Self {
        Self {
            id: descriptor.id,
            kind: descriptor.kind,
            position: descriptor.spawn,
            previous: descriptor.spawn,
            facing: Action::Right,
            state: 0,
            patrol: descriptor.patrol,
        }
    }

    pub(super) fn begin_tick(&mut self) {
        self.previous = self.position;
    }

    pub(super) fn view(self, height: u32) -> EntityView {
        let facing = match self.kind {
            Kind::Player | Kind::Guard => match self.facing {
                Action::Up => 0,
                Action::Right => 1,
                Action::Down => 2,
                Action::Left => 3,
                Action::Jump => 1,
            },
            Kind::Key | Kind::Exit => 0,
        };
        EntityView {
            id: self.id.0,
            kind: self.kind as u8,
            state: self.state | (facing << 6),
            x: self.position.x as i32 * TILE_SCALE,
            y: self.position.world_y(height) as i32 * TILE_SCALE,
            previous_x: self.previous.x as i32 * TILE_SCALE,
            previous_y: self.previous.world_y(height) as i32 * TILE_SCALE,
        }
    }
}

/// Published position is y-up and fixed-point with 256 units per tile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntityView {
    pub id: u16,
    pub kind: u8,
    pub state: u8,
    pub x: i32,
    pub y: i32,
    pub previous_x: i32,
    pub previous_y: i32,
}
