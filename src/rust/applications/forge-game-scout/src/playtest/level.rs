//! Bounded delivery and tick-boundary activation of cooked level data.

use crate::physics::Collider;
use crate::{
    AnimationTiming, Level, LevelId, LevelMode, LevelSpec, PatrolSpec, SpawnKind, SpawnSpec,
    SurfaceSpec,
};
use serde::Deserialize;

fn level_slot(level: &Level) -> u32 {
    match level.id() {
        LevelId::RoomOne => 1,
        LevelId::TraversalYard => 2,
    }
}

pub(super) fn decode(bytes: &[u8]) -> Option<(forge_playtest_web::AssetSlotId, Level, [i32; 4])> {
    let (level, collider) = CookedLevel::decode(bytes)?;
    let slot = forge_playtest_web::AssetSlotId(u16::try_from(level_slot(&level)).ok()?);
    Some((slot, level, collider))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedLevel {
    version: u16,
    id: CookedId,
    mode: CookedMode,
    width: u32,
    height: u32,
    tiles: Vec<String>,
    spawns: Vec<CookedSpawn>,
    atlas: String,
    surfaces: Vec<CookedSurface>,
    surface: String,
    timing: CookedTiming,
    collider: CookedCollider,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum CookedId {
    RoomOne,
    TraversalYard,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum CookedMode {
    Tile,
    Platform,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedSpawn {
    id: u16,
    kind: CookedKind,
    x: u32,
    y: u32,
    patrol: Option<CookedPatrol>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum CookedKind {
    Player,
    Key,
    Exit,
    Guard,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedPatrol {
    first_x: u32,
    last_x: u32,
    period_ticks: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedSurface {
    id: String,
    friction_q16: u32,
    restitution_q16: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedTiming {
    idle: [u32; 1],
    walk: [u32; 4],
    jump: [u32; 12],
    crouch: [u32; 4],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedCollider {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl CookedLevel {
    fn decode(bytes: &[u8]) -> Option<(Level, [i32; 4])> {
        let cooked: Self = serde_json::from_slice(bytes).ok()?;
        if cooked.version != 1 || cooked.atlas != "scout-atlas" {
            return None;
        }
        let edges = cooked.collider;
        let collider = Collider::from_edges(edges.left, edges.top, edges.right, edges.bottom)?;
        let level = Level::validate(LevelSpec {
            id: match cooked.id {
                CookedId::RoomOne => LevelId::RoomOne,
                CookedId::TraversalYard => LevelId::TraversalYard,
            },
            mode: match cooked.mode {
                CookedMode::Tile => LevelMode::Tile,
                CookedMode::Platform => LevelMode::Platform,
            },
            width: cooked.width,
            height: cooked.height,
            tiles: cooked.tiles,
            spawns: cooked
                .spawns
                .into_iter()
                .map(|spawn| SpawnSpec {
                    id: spawn.id,
                    kind: match spawn.kind {
                        CookedKind::Player => SpawnKind::Player,
                        CookedKind::Key => SpawnKind::Key,
                        CookedKind::Exit => SpawnKind::Exit,
                        CookedKind::Guard => SpawnKind::Guard,
                    },
                    x: spawn.x,
                    y: spawn.y,
                    patrol: spawn.patrol.map(|patrol| PatrolSpec {
                        first_x: patrol.first_x,
                        last_x: patrol.last_x,
                        period_ticks: patrol.period_ticks,
                    }),
                })
                .collect(),
            surfaces: cooked
                .surfaces
                .into_iter()
                .map(|surface| SurfaceSpec {
                    id: surface.id,
                    friction_q16: surface.friction_q16,
                    restitution_q16: surface.restitution_q16,
                })
                .collect(),
            surface: cooked.surface,
            timing: AnimationTiming {
                idle: cooked.timing.idle,
                walk: cooked.timing.walk,
                jump: cooked.timing.jump,
                crouch: cooked.timing.crouch,
            },
            collider,
        })
        .ok()?;
        Some((level, collider.edges()))
    }
}
