//! A one-entity title with its own movement input, entity key and clip durations.
use super::super::super::{AssetBinding, AssetRole, AssetSlotId, PlaytestGame};
use crate::wire;
use forge_game_engine::animation::{ClipCursor, ClipTable};
use forge_game_engine::entity::{EntityTable, Handle};
use forge_game_engine::{FixedClock, GameSimulation};
use serde::Deserialize;

pub const TITLE: &str = "lumen";
pub const CLIP: &str = "pulse";
pub const LEVEL: &str = "meadow";

#[derive(Clone, Deserialize)]
pub struct Level {
    id: String,
    entity: String,
    clip: String,
    durations: [u32; 3],
    start: i32,
    movement: i32,
    goal: i32,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Observation {
    pub tick: u32,
    pub position: i32,
    pub frame: usize,
    pub finished: bool,
}

pub struct Game {
    level: Level,
    epoch: u32,
    tick: u32,
    entities: EntityTable<String, (String, i32)>,
    player: Handle,
    cursor: ClipCursor,
}

impl Game {
    pub fn observation(&self) -> Observation {
        let position = self.entities.get(self.player).unwrap().1;
        Observation {
            tick: self.tick,
            position,
            frame: self.cursor.frame(),
            finished: position >= self.level.goal,
        }
    }
    pub fn entities(&self) -> Vec<String> {
        self.entities.live().map(|(name, _)| name.clone()).collect()
    }
}

impl GameSimulation for Game {
    type Input = bool;
    fn tick(&self) -> u32 {
        self.tick
    }
    fn replay_tick(&mut self, held: bool) -> bool {
        self.tick += 1;
        if held {
            self.entities.get_mut(self.player).unwrap().1 += self.level.movement;
        }
        ClipTable::new(&self.level.durations, 0, 2, true)
            .unwrap()
            .advance(&mut self.cursor);
        true
    }
}

impl PlaytestGame for Game {
    type Level = Level;
    type ReplayInput = bool;
    const CLIPS: &'static [&'static str] = &[CLIP];
    const ASSETS: &'static [AssetBinding] = &[
        AssetBinding {
            name: "manifest",
            role: AssetRole::Manifest,
            path: "manifest.json",
            dependencies: &[],
            optional_dependencies: &[],
            limit: 64 * 1024,
        },
        AssetBinding {
            name: LEVEL,
            role: AssetRole::Level,
            path: "levels/meadow.json",
            dependencies: &[],
            optional_dependencies: &["lumen-atlas"],
            limit: 8192,
        },
        AssetBinding {
            name: "lumen-atlas",
            role: AssetRole::Atlas,
            path: "atlas/manifest.json",
            dependencies: &["lumen-image"],
            optional_dependencies: &[],
            limit: 8192,
        },
        AssetBinding {
            name: "lumen-image",
            role: AssetRole::Image,
            path: "atlas/sheet.png",
            dependencies: &[],
            optional_dependencies: &[],
            limit: 8192,
        },
    ];
    fn initial() -> Self {
        // Empty journal prelude. The actual title starts at the verified level transition.
        Self::from_level(
            Level {
                id: "initial".into(),
                entity: "seed".into(),
                clip: "hold".into(),
                durations: [1; 3],
                start: 0,
                movement: 0,
                goal: 1,
            },
            1,
            0,
        )
    }
    fn decode_level(bytes: &[u8]) -> Option<(AssetSlotId, Level, [i32; 4])> {
        let level: Level = serde_json::from_slice(bytes).ok()?;
        ClipTable::new(&level.durations, 0, 2, true)?;
        (level.id == LEVEL && level.clip == CLIP && level.entity == TITLE).then_some((
            AssetSlotId(1),
            level,
            [0; 4],
        ))
    }
    fn from_level(level: Level, epoch: u32, _: u32) -> Self {
        let mut entities = EntityTable::new(epoch);
        let player = entities
            .insert(level.entity.clone(), (level.entity.clone(), level.start))
            .unwrap();
        let cursor = ClipTable::new(&level.durations, 0, 2, true)
            .unwrap()
            .start();
        Self {
            level,
            epoch,
            tick: 0,
            entities,
            player,
            cursor,
        }
    }
    fn epoch(&self) -> u32 {
        self.epoch
    }
    fn restart(&mut self) {
        *self = Self::from_level(self.level.clone(), self.epoch + 1, 0);
    }
    fn status(&self) -> u32 {
        self.observation().finished.into()
    }
    fn width(&self) -> u32 {
        1
    }
    fn height(&self) -> u32 {
        1
    }
    fn legacy_cell(&self, _: u32, _: u32) -> u32 {
        0
    }
    fn activation_boundary(&self, elapsed: u32) -> bool {
        FixedClock::default().reaches_tick(elapsed)
    }
    // The acceptance fixture drives GameSimulation and the shared archive reader directly.
    fn advance_observed(&mut self, _: u32, _: impl FnMut(u32, bool)) {
        unreachable!()
    }
    fn step_observed(&mut self, _: impl FnMut(u32, bool)) {
        unreachable!()
    }
    fn clear_input(&mut self) {
        unreachable!()
    }
    fn set_input(&mut self, _: u32, _: bool) {
        unreachable!()
    }
    fn trace_state(&self) -> wire::Trace {
        unreachable!()
    }
    fn set_trace_mask(&mut self, _: u32) {
        unreachable!()
    }
    fn publish_snapshot(&self, _: &mut [u8; wire::SNAPSHOT_SIZE]) {
        unreachable!()
    }
    fn publish_pose(&self, _: &mut [u8; wire::POSE_SIZE]) {
        unreachable!()
    }
    fn publish_trace(&self, _: &mut [u8; wire::TRACE_SIZE]) {
        unreachable!()
    }
    fn publish_collision(&self, _: &mut [u8; wire::collision::SIZE]) {
        unreachable!()
    }
}
