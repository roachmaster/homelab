//! Public room value contracts and internal simulation constants.

use crate::entity::{Handle, Position};
use crate::physics::MotionInput;

pub(super) const TICKS_PER_SECOND: u64 = 60;
pub(super) const MICROS_PER_SECOND: u64 = 1_000_000;
pub(super) const MAX_TICKS_PER_ADVANCE: u64 = 4;
pub(super) const INPUT_PHASE: u8 = 0;
pub(super) const SIMULATE_PHASE: u8 = 1;
pub(super) const PUBLISH_PHASE: u8 = 2;
pub(crate) const INPUT_CHANNEL: u8 = 0;
pub(super) const SIMULATION_CHANNEL: u8 = 1;
pub(super) const EVENT_CHANNEL: u8 = 2;
pub(super) const LEVEL_CHANNEL: u8 = 3;
pub(super) const HITCH_CHANNEL: u8 = 4;
pub(super) const ERROR_CHANNEL: u8 = 5;
pub(super) const TRACE_CHANNEL_MASK: u32 = (1 << (ERROR_CHANNEL + 1)) - 1;
pub(super) const DEFAULT_TRACE_MASK: u32 = TRACE_CHANNEL_MASK & !(1 << SIMULATION_CHANNEL);

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    Jump,
}

/// Input actually applied by the simulation at a tick, after resolving edges
/// and held directions. A replay does not need the original browser timing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectiveInput {
    Completed,
    Tile(Option<Action>),
    Platform(MotionInput),
}

/// Stable values for the room's presentation adapter.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cell {
    Floor = 0,
    Wall = 1,
    Key = 2,
    LockedExit = 3,
    OpenExit = 4,
    Player = 5,
    Guard = 6,
}

/// Stable values for the room's current objective.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    FindKey = 0,
    ExitUnlocked = 1,
    Completed = 2,
}

#[repr(u8)]
#[derive(Clone, Copy)]
pub(super) enum EventKind {
    KeyCollected = 1,
    ExitUnlocked = 2,
    Completed = 3,
    GuardBlocked = 4,
    Landed = 5,
    HeadBump = 6,
    WallContact = 7,
}

#[derive(Clone, Copy)]
pub(super) struct PendingEvent {
    pub(super) kind: EventKind,
    pub(super) target: Handle,
    pub(super) position: Position,
}

/// An event refers to an authored entity ID and gives the occurrence tile in y-up coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event {
    pub sequence: u32,
    pub tick: u32,
    pub target: u16,
    pub kind: u8,
    pub x: u16,
    pub y: u16,
}

/// A trace record carries an epoch-scoped sequence. Input records carry the
/// effective movement action applied on this tick, including held repeats.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TraceRecord {
    pub sequence: u32,
    pub tick: u32,
    pub phase: u8,
    pub channel: u8,
    pub target: u16,
    pub data: u32,
}
