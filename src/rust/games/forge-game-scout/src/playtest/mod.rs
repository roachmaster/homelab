//! Scout's bindings for the standalone playtest WebAssembly module.
mod input;
mod level;
mod publish;

use crate::{Action, Cell, EffectiveInput, Level, Room};
use forge_playtest_web::{wire, AssetBinding, AssetRole, AssetSlotId, PlaytestGame};

impl PlaytestGame for Room {
    type Level = Level;
    type ReplayInput = input::Input;

    // Array indices are the public browser ABI slot IDs and archived replay IDs.
    const ASSETS: &'static [AssetBinding] = &[
        AssetBinding {
            name: "manifest",
            role: AssetRole::Manifest,
            path: "manifest.json",
            dependencies: &[],
            optional_dependencies: &[],
            limit: 16 * 1024,
        },
        AssetBinding {
            name: "room-one",
            role: AssetRole::Level,
            path: "levels/room-one.json",
            dependencies: &[],
            optional_dependencies: &["scout-atlas"],
            limit: 16 * 1024,
        },
        AssetBinding {
            name: "traversal-yard",
            role: AssetRole::Level,
            path: "levels/traversal-yard.json",
            dependencies: &[],
            optional_dependencies: &["scout-atlas"],
            limit: 16 * 1024,
        },
        AssetBinding {
            name: "scout-atlas",
            role: AssetRole::Atlas,
            path: "atlas/manifest.json",
            dependencies: &["scout-atlas-image"],
            optional_dependencies: &[],
            limit: 256 * 1024,
        },
        AssetBinding {
            name: "scout-atlas-image",
            role: AssetRole::Image,
            path: "atlas/sheet.png",
            dependencies: &[],
            optional_dependencies: &[],
            limit: 8 * 1024 * 1024,
        },
    ];
    const CLIPS: &'static [&'static str] = &["idle", "walk", "jump", "crouch"];

    fn initial() -> Self {
        Self::new()
    }
    fn decode_level(bytes: &[u8]) -> Option<(AssetSlotId, Level, [i32; 4])> {
        level::decode(bytes)
    }
    fn from_level(level: Level, epoch: u32, trace_mask: u32) -> Self {
        Self::from_validated(level, epoch, trace_mask)
    }
    fn width(&self) -> u32 {
        Room::width(self)
    }
    fn height(&self) -> u32 {
        Room::height(self)
    }
    fn legacy_cell(&self, x: u32, y: u32) -> u32 {
        let cell = self.cell(x, y);
        if cell == Cell::Guard as u32 {
            Cell::Wall as u32
        } else {
            cell
        }
    }
    fn status(&self) -> u32 {
        Room::status(self)
    }
    fn epoch(&self) -> u32 {
        Room::epoch(self)
    }
    fn activation_boundary(&self, elapsed: u32) -> bool {
        Room::activation_boundary(self, elapsed)
    }
    fn advance_observed(&mut self, elapsed: u32, observe: impl FnMut(u32, EffectiveInput)) {
        Room::advance_observed(self, elapsed, observe);
    }
    fn step_observed(&mut self, observe: impl FnMut(u32, EffectiveInput)) {
        Room::step_observed(self, observe);
    }
    fn clear_input(&mut self) {
        Room::clear_input(self)
    }
    fn set_input(&mut self, action: u32, pressed: bool) {
        let action = match action {
            0 => Action::Up,
            1 => Action::Down,
            2 => Action::Left,
            3 => Action::Right,
            4 => Action::Jump,
            _ => return,
        };
        self.input(action, pressed);
    }
    fn restart(&mut self) {
        Room::restart(self);
    }
    fn trace_state(&self) -> wire::Trace {
        wire::Trace {
            epoch: self.epoch(),
            latest: self.trace_latest_sequence(),
            dropped: self.trace_dropped(),
            mask: self.trace_mask(),
            complete: self.trace_replay_complete(),
        }
    }
    fn set_trace_mask(&mut self, mask: u32) {
        Room::set_trace_mask(self, mask);
    }
    fn publish_snapshot(&self, buffer: &mut [u8; wire::SNAPSHOT_SIZE]) {
        publish::snapshot(self, buffer)
    }
    fn publish_trace(&self, buffer: &mut [u8; wire::TRACE_SIZE]) {
        publish::trace(self, buffer)
    }
    fn publish_pose(&self, buffer: &mut [u8; wire::POSE_SIZE]) {
        publish::pose(self, buffer)
    }
    fn publish_collision(&self, buffer: &mut [u8; wire::collision::SIZE]) {
        publish::collision(self, buffer)
    }
}

forge_playtest_web::export_playtest_wasm!(Room);
