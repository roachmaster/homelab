use crate::entity::{Descriptor, EntityId, Kind, Position};
use crate::physics::{Collider, Normal, RayTarget, Vector, TILE};
use crate::queries::{tile_collider, CollisionFilter, CollisionTargets};
use crate::{
    AnimationTiming, Level, LevelId, LevelMode, LevelSpec, Room, SpawnKind, SpawnSpec, SurfaceSpec,
};

#[test]
fn phantom_filters_and_keeps_the_nearest_eight_with_stable_ties() {
    let mut room = Room::new();
    for id in (10..20).rev() {
        room.table
            .spawn(
                &room.level,
                Descriptor {
                    id: EntityId(id),
                    kind: Kind::Key,
                    spawn: Position {
                        x: if id < 16 { 1 } else { 2 },
                        y: 1,
                    },
                    patrol: None,
                },
            )
            .unwrap();
    }

    let query = Collider::new(2 * TILE, TILE).unwrap();
    let (_, anchor) = tile_collider(Position { x: 2, y: 1 });
    let hits = room.phantom_overlap(
        query,
        anchor,
        CollisionFilter {
            targets: CollisionTargets::Triggers,
            exclude: None,
        },
    );
    assert_eq!(
        hits.ids().collect::<Vec<_>>(),
        [16, 17, 18, 19, 10, 11, 12, 13]
    );
    assert_eq!(hits.dropped(), 2);

    let hits = room.phantom_overlap(
        query,
        anchor,
        CollisionFilter {
            targets: CollisionTargets::Characters,
            exclude: Some(1),
        },
    );
    assert_eq!(hits.ids().len(), 0);
    assert_eq!(hits.dropped(), 0);
}

#[test]
fn phantom_uses_the_platform_collider_and_leaves_state_intact() {
    let level = Level::validate(LevelSpec {
        id: LevelId::TraversalYard,
        mode: LevelMode::Platform,
        width: 5,
        height: 3,
        tiles: ["#####", "#...#", "#####"].map(str::to_owned).into(),
        spawns: [SpawnKind::Player, SpawnKind::Key, SpawnKind::Exit]
            .into_iter()
            .enumerate()
            .map(|(index, kind)| SpawnSpec {
                id: index as u16 + 1,
                kind,
                x: index as u32 + 1,
                y: 1,
                patrol: None,
            })
            .collect(),
        surfaces: vec![SurfaceSpec {
            id: "floor".into(),
            friction_q16: 0,
            restitution_q16: 0,
        }],
        surface: "floor".into(),
        timing: AnimationTiming::default(),
        collider: Collider::default(),
    })
    .unwrap();
    let room = Room::from_validated(level, 1, 0);
    let before = room.motion().unwrap();
    let filter = CollisionFilter {
        targets: CollisionTargets::Characters,
        exclude: None,
    };
    let query = Collider::new(TILE / 32, TILE / 2).unwrap();
    let beside = Vector {
        x: before.position.x - 3 * TILE / 8,
        y: before.position.y,
    };

    assert_eq!(room.phantom_overlap(query, beside, filter).ids().len(), 0);
    assert_eq!(
        room.phantom_overlap(query, before.position, filter)
            .ids()
            .next(),
        Some(1)
    );
    assert_eq!(room.tick(), 0);
    assert_eq!(room.motion().unwrap(), before);
    assert_eq!(room.events().count(), 0);
}

#[test]
fn room_ray_selects_filtered_entities_or_terrain_in_exact_hit_order() {
    let mut room = Room::new();
    for id in [11, 10] {
        room.table
            .spawn(
                &room.level,
                Descriptor {
                    id: EntityId(id),
                    kind: Kind::Key,
                    spawn: Position { x: 2, y: 1 },
                    patrol: None,
                },
            )
            .unwrap();
    }
    let origin = Vector {
        x: 3 * TILE / 2,
        y: 3 * TILE / 2,
    };
    let delta = Vector { x: 4 * TILE, y: 0 };
    let mut filter = CollisionFilter {
        targets: CollisionTargets::AllEntities,
        exclude: None,
    };
    let initial = room.cast_ray(origin, delta, filter).unwrap();
    assert_eq!(initial.target, RayTarget::Entity(1));
    assert_eq!(initial.point, origin);
    assert_eq!(initial.distance, 0);

    filter.exclude = Some(1);
    let nearby = room.cast_ray(origin, delta, filter).unwrap();
    assert_eq!(nearby.target, RayTarget::Entity(10));
    assert_eq!(
        nearby.point,
        Vector {
            x: 2 * TILE,
            y: origin.y
        }
    );
    assert_eq!(nearby.distance, TILE / 2);
    assert_eq!(nearby.normal, Normal::Left);

    filter.targets = CollisionTargets::Characters;
    let wall = room.cast_ray(origin, delta, filter).unwrap();
    assert_eq!(wall.target, RayTarget::Tile { x: 4, y: 1 });
    assert_eq!(wall.distance, 5 * TILE / 2);
    assert_eq!(wall.normal, Normal::Left);
    assert_eq!(room.tick(), 0);
    assert_eq!(room.events().count(), 0);
}

#[test]
fn room_ray_reports_floor_occludes_locked_exit_and_misses_clear_space() {
    let room = Room::new();
    let filter = CollisionFilter {
        targets: CollisionTargets::AllEntities,
        exclude: None,
    };
    let origin = Vector {
        x: 5 * TILE / 2,
        y: 3 * TILE / 2,
    };
    let floor = room
        .cast_ray(origin, Vector { x: 0, y: TILE }, filter)
        .unwrap();
    assert_eq!(floor.target, RayTarget::Tile { x: 2, y: 2 });
    assert_eq!(
        floor.point,
        Vector {
            x: origin.x,
            y: 2 * TILE
        }
    );
    assert_eq!(floor.distance, TILE / 2);
    assert_eq!(floor.normal, Normal::Up);
    assert!(room
        .cast_ray(origin, Vector { x: TILE / 4, y: 0 }, filter)
        .is_none());

    let origin = Vector {
        x: 23 * TILE / 2,
        y: 11 * TILE / 2,
    };
    let exit = room
        .cast_ray(origin, Vector { x: 0, y: -TILE }, filter)
        .unwrap();
    assert_eq!(exit.target, RayTarget::Tile { x: 11, y: 4 });
    assert_eq!(exit.normal, Normal::Down);
}
