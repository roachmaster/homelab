//! Room state, construction, read-only inspection views, and collision grid.

use super::model::{
    Action, Cell, Event, Status, TraceRecord, DEFAULT_TRACE_MASK, LEVEL_CHANNEL, MICROS_PER_SECOND,
    PUBLISH_PHASE, TICKS_PER_SECOND, TRACE_CHANNEL_MASK,
};
use crate::animation::{Animator, PlayerPose};
use crate::entity::{Entity, EntityView, Handle, Kind, Position, Table};
use crate::input::InputBuffer;
use crate::level::{Level, LevelMode};
use crate::physics::{Character, MotionFrame, TileGrid, Vector, TILE};
use crate::util::Ring;
use std::sync::Arc;

/// An independent authored room with a fixed simulation clock.
pub struct Room {
    pub(crate) level: Arc<Level>,
    pub(crate) table: Table,
    pub(super) player: Handle,
    pub(super) key: Option<Handle>,
    pub(crate) exit: Handle,
    pub(super) guard: Option<Handle>,
    pub(crate) character: Option<Character>,
    pub(super) animator: Animator,
    pub(crate) status: Status,
    pub(super) epoch: u32,
    pub(super) tick: u32,
    pub(super) tick_fraction: u64,
    pub(super) ticks_run: u32,
    pub(super) ticks_dropped: u32,
    pub(super) input: InputBuffer,
    pub(super) input_dropped: u32,
    pub(super) events: Ring<Event, 64>,
    pub(super) stale_events: u32,
    pub(super) trace: Ring<TraceRecord, 512>,
    pub(super) trace_mask: u32,
    pub(super) replay_complete: bool,
}

impl Room {
    pub fn new() -> Self {
        Self::from_level(Arc::new(Level::builtin()), 1, DEFAULT_TRACE_MASK)
    }

    pub fn from_validated(level: Level, epoch: u32, trace_mask: u32) -> Self {
        Self::from_level(Arc::new(level), epoch, trace_mask & TRACE_CHANNEL_MASK)
    }

    fn from_level(level: Arc<Level>, epoch: u32, trace_mask: u32) -> Self {
        let mut table = Table::new(epoch);
        let player = table.spawn(&level, level.player).expect("validated player");
        let key = table.spawn(&level, level.key).expect("validated key");
        let exit = table.spawn(&level, level.exit).expect("validated exit");
        let guard = level
            .guard
            .map(|guard| table.spawn(&level, guard).expect("validated guard"));
        let character = (level.mode == LevelMode::Platform)
            .then(|| level.spawn_character().expect("validated platform spawn"));
        let mut room = Self {
            level,
            table,
            player,
            key: Some(key),
            exit,
            guard,
            character,
            animator: Animator::new(),
            status: Status::FindKey,
            epoch,
            tick: 0,
            tick_fraction: 0,
            ticks_run: 0,
            ticks_dropped: 0,
            input: InputBuffer::new(),
            input_dropped: 0,
            events: Ring::new(),
            stale_events: 0,
            trace: Ring::new(),
            trace_mask,
            replay_complete: true,
        };
        room.record_trace(PUBLISH_PHASE, LEVEL_CHANNEL, 0, u32::from(epoch != 1));
        room
    }

    /// Rebuilds the room under a fresh epoch. Exhausting the epoch counter
    /// leaves the final run intact, so handles and event IDs never alias.
    pub fn restart(&mut self) {
        if let Some(epoch) = self.epoch.checked_add(1) {
            *self = Self::from_level(Arc::clone(&self.level), epoch, self.trace_mask);
        }
    }

    pub fn width(&self) -> u32 {
        self.level.width
    }

    pub fn height(&self) -> u32 {
        self.level.height
    }

    /// Returns the cell code with x increasing rightward and y increasing
    /// downward. The player occupies its tile visually. Outside cells are walls.
    pub fn cell(&self, x: u32, y: u32) -> u32 {
        let position = Position { x, y };
        let cell = if position == self.entity(self.player).position {
            Cell::Player
        } else if self
            .guard
            .is_some_and(|guard| position == self.entity(guard).position)
        {
            Cell::Guard
        } else if self
            .key
            .is_some_and(|key| self.entity(key).position == position)
        {
            Cell::Key
        } else if position == self.entity(self.exit).position {
            if self.status == Status::FindKey {
                Cell::LockedExit
            } else {
                Cell::OpenExit
            }
        } else if self.level.solid(position) {
            Cell::Wall
        } else {
            Cell::Floor
        };
        cell as u32
    }

    pub fn status(&self) -> u32 {
        self.status as u32
    }

    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    pub fn tick(&self) -> u32 {
        self.tick
    }

    /// The residual simulation time in millionths of one fixed tick.
    pub fn interpolation(&self) -> u32 {
        self.tick_fraction as u32
    }

    /// Prepared rooms can replace this run only before a simulation tick.
    /// A completed room is already resting at a published boundary.
    pub fn activation_boundary(&self, elapsed_micros: u32) -> bool {
        elapsed_micros != 0
            && (self.status == Status::Completed
                || self.tick_fraction + u64::from(elapsed_micros) * TICKS_PER_SECOND
                    >= MICROS_PER_SECOND)
    }

    pub fn ticks_run(&self) -> u32 {
        self.ticks_run
    }

    pub fn ticks_dropped(&self) -> u32 {
        self.ticks_dropped
    }

    pub fn input_depth(&self) -> u32 {
        self.input.len()
    }

    pub fn input_dropped(&self) -> u32 {
        self.input_dropped
    }

    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.iter()
    }

    /// Count of evicted published events and rejected stale targets in this epoch.
    pub fn events_dropped(&self) -> u32 {
        self.events.dropped().saturating_add(self.stale_events)
    }

    pub fn entities(&self) -> impl Iterator<Item = EntityView> + '_ {
        self.table.views(self.height()).map(|mut entity| {
            if entity.kind == Kind::Player as u8 {
                if let Some(motion) = self.motion() {
                    (entity.x, entity.y) = self.wire_position(motion.position);
                    (entity.previous_x, entity.previous_y) = self.wire_position(motion.previous);
                }
            }
            entity
        })
    }

    pub fn pose(&self) -> PlayerPose {
        let player = self.entity(self.player);
        self.animator
            .view(player.id.0, player.facing == Action::Left, self.motion())
    }

    pub fn motion(&self) -> Option<MotionFrame> {
        self.character.as_ref().map(Character::frame)
    }

    fn wire_position(&self, anchor: Vector) -> (i32, i32) {
        // v1 publishes tile anchors in y-up space. Physics owns a center-x,
        // foot-y anchor in the grid's continuous y-down space.
        (
            (anchor.x - TILE / 2) / 256,
            (self.height() as i32 * TILE - anchor.y) / 256,
        )
    }

    pub fn trace(&self) -> impl Iterator<Item = TraceRecord> + '_ {
        self.trace.iter()
    }

    pub fn trace_latest_sequence(&self) -> u32 {
        self.trace.latest()
    }

    pub fn trace_dropped(&self) -> u32 {
        self.trace.dropped()
    }

    pub fn trace_replay_complete(&self) -> bool {
        self.replay_complete && self.trace.dropped() == 0
    }

    pub fn trace_mask(&self) -> u32 {
        self.trace_mask
    }

    pub fn set_trace_mask(&mut self, mask: u32) {
        self.trace_mask = mask & TRACE_CHANNEL_MASK;
    }

    pub(crate) fn entity(&self, handle: Handle) -> &Entity {
        self.table.get(handle).expect("Room One live entity")
    }
}

impl Default for Room {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct RoomCollision<'a> {
    pub(crate) level: &'a Level,
    pub(crate) closed_exit: Option<Position>,
}

impl TileGrid for RoomCollision<'_> {
    fn width(&self) -> u32 {
        self.level.width
    }

    fn height(&self) -> u32 {
        self.level.height
    }

    fn is_solid(&self, x: u32, y: u32) -> bool {
        self.closed_exit == Some(Position { x, y }) || self.level.is_solid(x, y)
    }
}
