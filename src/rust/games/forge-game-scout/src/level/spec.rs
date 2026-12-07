//! Authored level specifications and admission error kinds.

use crate::physics::Collider;
use crate::AnimationTiming;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LevelId {
    RoomOne,
    TraversalYard,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LevelMode {
    Tile,
    Platform,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpawnKind {
    Player,
    Key,
    Exit,
    Guard,
}

#[derive(Clone, Copy, Debug)]
pub struct PatrolSpec {
    pub first_x: u32,
    pub last_x: u32,
    pub period_ticks: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct SpawnSpec {
    pub id: u16,
    pub kind: SpawnKind,
    pub x: u32,
    pub y: u32,
    pub patrol: Option<PatrolSpec>,
}

#[derive(Clone, Debug)]
pub struct SurfaceSpec {
    pub id: String,
    pub friction_q16: u32,
    pub restitution_q16: u32,
}

#[derive(Clone, Debug)]
pub struct LevelSpec {
    pub id: LevelId,
    pub mode: LevelMode,
    pub width: u32,
    pub height: u32,
    pub tiles: Vec<String>,
    pub spawns: Vec<SpawnSpec>,
    pub surfaces: Vec<SurfaceSpec>,
    pub surface: String,
    pub timing: AnimationTiming,
    pub collider: Collider,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LevelError {
    Mode,
    Board,
    Spawn,
    Surface,
    Animation,
    Collider,
}
