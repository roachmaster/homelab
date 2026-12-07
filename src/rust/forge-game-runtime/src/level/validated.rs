//! Validated level board and admission checks.

use crate::entity::{Descriptor, EntityId, Kind, Patrol, Position};
use crate::level::spec::{
    LevelError, LevelId, LevelMode, LevelSpec, SpawnKind, SurfaceSpec,
};
use crate::physics::{Character, Collider, TileGrid, Vector, TILE};
use crate::AnimationTiming;

/// Level data can be reused across independent runs. The step consumes a
/// compact tile grid and validated descriptors with no dependency on a file
/// name, allocator call, or external resource lookup.
#[derive(Clone)]
pub struct Level {
    pub(crate) id: LevelId,
    pub(crate) mode: LevelMode,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(super) tiles: Box<[u8]>,
    pub(crate) player: Descriptor,
    pub(crate) key: Descriptor,
    pub(crate) exit: Descriptor,
    pub(crate) guard: Option<Descriptor>,
    pub(super) surface: SurfaceSpec,
    pub(crate) timing: AnimationTiming,
    pub(crate) collider: Collider,
}

impl Level {
    pub fn validate(spec: LevelSpec) -> Result<Self, LevelError> {
        if !matches!(
            (spec.id, spec.mode),
            (LevelId::RoomOne, LevelMode::Tile) | (LevelId::TraversalYard, LevelMode::Platform)
        ) {
            return Err(LevelError::Mode);
        }
        if !(3..=64).contains(&spec.width)
            || !(3..=64).contains(&spec.height)
            || spec.tiles.len() != spec.height as usize
        {
            return Err(LevelError::Board);
        }
        if !spec.timing.valid() {
            return Err(LevelError::Animation);
        }
        let [left, top, right, bottom] = spec.collider.edges();
        if left >= 0 || right <= 0 || top >= 0 || bottom != 0 || right - left > TILE || -top > TILE
        {
            return Err(LevelError::Collider);
        }
        let mut tiles = Vec::with_capacity((spec.width * spec.height) as usize);
        for (y, row) in spec.tiles.iter().enumerate() {
            if row.len() != spec.width as usize {
                return Err(LevelError::Board);
            }
            for (x, tile) in row.bytes().enumerate() {
                let boundary = x == 0
                    || y == 0
                    || x + 1 == spec.width as usize
                    || y + 1 == spec.height as usize;
                if !matches!(tile, b'.' | b'#') || (boundary && tile != b'#') {
                    return Err(LevelError::Board);
                }
                tiles.push(tile);
            }
        }
        if spec.surfaces.is_empty()
            || spec.surfaces.len() > 32
            || spec.surfaces.iter().enumerate().any(|(index, item)| {
                item.id.is_empty()
                    || item.id.len() > 64
                    || !item.id.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
                    || item.friction_q16 > TILE as u32
                    || item.restitution_q16 > TILE as u32
                    || spec.surfaces[..index]
                        .iter()
                        .any(|prior| prior.id == item.id)
            })
        {
            return Err(LevelError::Surface);
        }
        let surface = spec
            .surfaces
            .into_iter()
            .find(|surface| surface.id == spec.surface)
            .ok_or(LevelError::Surface)?;

        if !(3..=4).contains(&spec.spawns.len()) {
            return Err(LevelError::Spawn);
        }
        let mut descriptors = [None; 4];
        for (index, row) in spec.spawns.iter().enumerate() {
            if row.id == 0
                || spec.spawns[..index]
                    .iter()
                    .any(|prior| prior.id == row.id || (prior.x, prior.y) == (row.x, row.y))
                || row.x >= spec.width
                || row.y >= spec.height
                || tiles[(row.y * spec.width + row.x) as usize] != b'.'
            {
                return Err(LevelError::Spawn);
            }
            let kind = match row.kind {
                SpawnKind::Player => Kind::Player,
                SpawnKind::Key => Kind::Key,
                SpawnKind::Exit => Kind::Exit,
                SpawnKind::Guard => Kind::Guard,
            };
            let slot = &mut descriptors[kind as usize - 1];
            if slot.is_some() || matches!(kind, Kind::Guard) != row.patrol.is_some() {
                return Err(LevelError::Spawn);
            }
            if let Some(patrol) = row.patrol {
                if spec.mode == LevelMode::Platform
                    || patrol.first_x >= patrol.last_x
                    || patrol.last_x >= spec.width
                    || patrol.period_ticks == 0
                    || !(patrol.first_x..=patrol.last_x).contains(&row.x)
                    || !(patrol.first_x..=patrol.last_x)
                        .all(|x| tiles[(row.y * spec.width + x) as usize] == b'.')
                {
                    return Err(LevelError::Spawn);
                }
            }
            *slot = Some(Descriptor {
                id: EntityId(row.id),
                kind,
                spawn: Position { x: row.x, y: row.y },
                patrol: row.patrol.map(|patrol| Patrol {
                    first_x: patrol.first_x,
                    last_x: patrol.last_x,
                    period_ticks: patrol.period_ticks,
                }),
            });
        }
        let [Some(player), Some(key), Some(exit), guard] = descriptors else {
            return Err(LevelError::Spawn);
        };
        let level = Self {
            id: spec.id,
            mode: spec.mode,
            width: spec.width,
            height: spec.height,
            tiles: tiles.into_boxed_slice(),
            player,
            key,
            exit,
            guard,
            surface,
            timing: spec.timing,
            collider: spec.collider,
        };
        if level.mode == LevelMode::Platform && level.spawn_character().is_none() {
            return Err(LevelError::Spawn);
        }
        Ok(level)
    }

    pub fn id(&self) -> LevelId {
        self.id
    }

    pub fn surface(&self) -> &SurfaceSpec {
        &self.surface
    }

    pub(crate) fn solid(&self, position: Position) -> bool {
        self.is_solid(position.x, position.y)
    }

    pub(crate) fn spawn_character(&self) -> Option<Character> {
        let spawn = self.player.spawn;
        let foot = Vector {
            x: spawn.x as i32 * TILE + TILE / 2,
            y: (spawn.y as i32 + 1) * TILE,
        };
        Character::spawn(self, foot, self.collider)
    }
}

impl TileGrid for Level {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn is_solid(&self, x: u32, y: u32) -> bool {
        x >= self.width || y >= self.height || self.tiles[(y * self.width + x) as usize] == b'#'
    }
}
