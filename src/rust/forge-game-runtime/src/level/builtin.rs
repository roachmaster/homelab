//! Built-in Room One level layout and spawn descriptors.

use crate::entity::{Descriptor, EntityId, Kind, Patrol, Position};
use crate::level::spec::{LevelId, LevelMode, SurfaceSpec};
use crate::level::validated::Level;
use crate::physics::Collider;
use crate::AnimationTiming;

const WIDTH: u32 = 13;
const HEIGHT: u32 = 9;
const PLAYER: Descriptor = Descriptor {
    id: EntityId(1),
    kind: Kind::Player,
    spawn: Position { x: 1, y: 1 },
    patrol: None,
};
const KEY: Descriptor = Descriptor {
    id: EntityId(2),
    kind: Kind::Key,
    spawn: Position { x: 1, y: 7 },
    patrol: None,
};
const EXIT: Descriptor = Descriptor {
    id: EntityId(3),
    kind: Kind::Exit,
    spawn: Position { x: 11, y: 4 },
    patrol: None,
};
pub(crate) const GUARD_PATROL: Patrol = Patrol {
    first_x: 5,
    last_x: 10,
    period_ticks: 12,
};
pub(crate) const GUARD: Descriptor = Descriptor {
    id: EntityId(4),
    kind: Kind::Guard,
    spawn: Position { x: 6, y: 1 },
    patrol: Some(GUARD_PATROL),
};
const MAP: [&[u8; WIDTH as usize]; HEIGHT as usize] = [
    b"#############",
    b"#...#.......#",
    b"###.#.#####.#",
    b"#...#...#...#",
    b"#.#####.#.#.#",
    b"#.....#.#...#",
    b"###.#.#.###.#",
    b"#...#.......#",
    b"#############",
];

impl Level {
    pub(crate) fn builtin() -> Self {
        Self {
            id: LevelId::RoomOne,
            mode: LevelMode::Tile,
            width: WIDTH,
            height: HEIGHT,
            tiles: MAP
                .into_iter()
                .flat_map(|row| row.iter().copied())
                .collect(),
            player: PLAYER,
            key: KEY,
            exit: EXIT,
            guard: Some(GUARD),
            timing: AnimationTiming::default(),
            collider: Collider::default(),
            surface: SurfaceSpec {
                id: "stone".into(),
                friction_q16: 16_384,
                restitution_q16: 0,
            },
        }
    }
}
