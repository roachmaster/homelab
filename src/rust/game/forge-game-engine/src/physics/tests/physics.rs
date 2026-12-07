use crate::physics::CharacterTuning;
use crate::physics::{
    cast_ray, sweep_tiles, Character, Collider, Horizontal, MotionInput, MotionPhase, Normal,
    TileGrid, Vector, TILE,
};

struct Grid {
    added: &'static [(u32, u32)],
}

impl TileGrid for Grid {
    fn width(&self) -> u32 {
        10
    }

    fn height(&self) -> u32 {
        8
    }

    fn is_solid(&self, x: u32, y: u32) -> bool {
        assert!(x < self.width() && y < self.height());
        y >= 6 || self.added.contains(&(x, y))
    }
}

fn ground() -> Grid {
    Grid { added: &[] }
}

fn at(x: i32, y: i32) -> Vector {
    Vector { x, y }
}

#[test]
fn jump_apex_and_landing_are_fixed_tick_and_a_single_event() {
    let grid = ground();
    let floor = at(3 * TILE + TILE / 2, 6 * TILE);
    let mut character = Character::spawn(&grid, floor, Collider::default()).unwrap();
    assert!(character.frame().grounded);
    let run: Vec<_> = (1..=35)
        .map(|tick| {
            character.step(
                &grid,
                MotionInput {
                    jump: tick == 1,
                    ..MotionInput::default()
                },
            )
        })
        .collect();
    let apex = run
        .iter()
        .enumerate()
        .min_by_key(|(_, frame)| frame.position.y)
        .unwrap();
    assert_eq!(apex.0 + 1, 14);
    assert_eq!(floor.y - apex.1.position.y, 61_117);
    assert_eq!(run[0].phase, MotionPhase::Rise);
    assert_eq!(run[14].phase, MotionPhase::Fall);
    let landings: Vec<_> = run
        .iter()
        .enumerate()
        .filter(|(_, frame)| frame.landed.is_some())
        .collect();
    assert_eq!(landings.len(), 1);
    let (index, landed) = landings[0];
    assert_eq!(index + 1, 29);
    assert_eq!(landed.phase, MotionPhase::Land);
    assert_eq!(landed.position, floor);
    assert_eq!(landed.previous, run[index - 1].position);
    let event = landed.landed.unwrap();
    assert_eq!(event.normal, Normal::Up);
    assert_eq!(event.first_seen_tick, 29);
    assert!(event.impact_speed > 0);
    assert_eq!(run[34].contacts.ground.unwrap().first_seen_tick, 29);
}

#[test]
fn sweep_stops_at_first_plane_even_when_endpoints_are_clear() {
    let grid = Grid { added: &[(3, 4)] };
    let root = at(2 * TILE + TILE * 5 / 8, 5 * TILE);
    let collider = Collider::new(TILE / 8, TILE * 3 / 4).unwrap();
    let delta = at(TILE * 3 / 2, 0);
    assert!(Character::spawn(&grid, root, collider).is_some());
    assert!(Character::spawn(&grid, at(root.x + delta.x, root.y), collider).is_some());
    let hit = sweep_tiles(&grid, root, collider, delta).unwrap();
    assert_eq!((hit.contact.tile_x, hit.contact.tile_y), (3, 4));
    assert_eq!(hit.contact.normal, Normal::Left);
    assert_eq!(hit.contact.time_of_impact, TILE as u32 / 6);
    assert_eq!(hit.position, at(3 * TILE - TILE / 8, 5 * TILE));
    let threshold_hit = sweep_tiles(&grid, root, collider, at(TILE, 0)).unwrap();
    assert_eq!(threshold_hit.contact.time_of_impact, TILE as u32 / 4);
}

#[test]
fn step_up_requires_head_clearance_and_wall_events_are_stable() {
    let root = at(4 * TILE - TILE / 4, 6 * TILE);
    let motion = MotionInput {
        horizontal: Horizontal::Right,
        jump: false,
    };
    let step = Grid { added: &[(4, 5)] };
    let mut character = Character::spawn(&step, root, Collider::default()).unwrap();
    let raised = character.step(&step, motion);
    assert_eq!(
        raised.position,
        at(root.x + CharacterTuning::default().run_speed, root.y - TILE)
    );
    assert!(raised.grounded);
    assert!(raised.wall_contact.is_none());
    assert!(raised.landed.is_none());

    let blocked = Grid {
        added: &[(4, 4), (4, 5)],
    };
    let mut character = Character::spawn(&blocked, root, Collider::default()).unwrap();
    let first = character.step(&blocked, motion);
    assert_eq!(first.position, root);
    assert_eq!(first.wall_contact.unwrap().first_seen_tick, 1);
    let second = character.step(&blocked, motion);
    assert!(second.wall_contact.is_none());
    assert_eq!(second.contacts.wall.unwrap().first_seen_tick, 1);
    character.step(&blocked, MotionInput::default());
    assert_eq!(
        character
            .step(&blocked, motion)
            .wall_contact
            .unwrap()
            .first_seen_tick,
        4
    );
}

#[test]
fn upward_motion_resolves_ceiling_once_and_returns_to_fall() {
    let grid = Grid { added: &[(3, 4)] };
    let root = at(3 * TILE + TILE / 2, 6 * TILE);
    let mut character = Character::spawn(&grid, root, Collider::default()).unwrap();
    let mut head = None;
    for tick in 1..20 {
        let frame = character.step(
            &grid,
            MotionInput {
                jump: tick == 1,
                ..MotionInput::default()
            },
        );
        if let Some(bump) = frame.head_bump {
            assert!(head.replace(bump).is_none());
            assert_eq!(frame.phase, MotionPhase::Fall);
            assert_eq!(frame.position.y, 5 * TILE + TILE * 3 / 4);
            assert_eq!(frame.velocity.y, 0);
        }
    }
    assert_eq!(head.unwrap().normal, Normal::Down);
}

#[test]
fn queries_are_read_only_and_report_solid_boundary_planes() {
    let grid = ground();
    let origin = at(2 * TILE + TILE / 2, 5 * TILE);
    let hit = cast_ray(&grid, origin, at(0, 2 * TILE)).unwrap();
    assert_eq!(hit.contact.normal, Normal::Up);
    assert_eq!(hit.distance, TILE);
    assert_eq!(hit.point, at(origin.x, 6 * TILE));
    assert!(cast_ray(&grid, origin, at(0, -TILE)).is_none());
    let boundary = cast_ray(&grid, origin, at(-4 * TILE, 0)).unwrap();
    assert_eq!(boundary.point.x, 0);
    assert_eq!(boundary.contact.tile_x, -1);
    assert_eq!(boundary.contact.normal, Normal::Right);

    let shape = Collider::default();
    let moving = Character::spawn(&grid, origin, shape).unwrap();
    let before = moving.frame();
    assert!(shape.overlaps(origin, shape, at(origin.x + 1, origin.y)));
    assert!(!shape.overlaps(origin, shape, at(origin.x + TILE / 2, origin.y)));
    assert_eq!(moving.frame(), before);
    assert!(Collider::new(i32::MIN, TILE).is_none());
    assert!(Character::spawn(&grid, at(origin.x, 7 * TILE), shape).is_none());
}
