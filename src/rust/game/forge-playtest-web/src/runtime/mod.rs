//! Per-title catalog and runtime publication interface for the browser playtest.
mod abi;
mod asset;
mod exports;
mod level;
mod replay;

use crate::wire;
pub use abi::Host;
pub use asset::{AssetBinding, AssetRole, AssetSlotId};
use forge_game_engine::GameSimulation;
use serde::{de::DeserializeOwned, Serialize};

pub trait PlaytestGame: GameSimulation + Sized {
    type Level: Clone;
    type ReplayInput: Copy
        + Eq
        + Serialize
        + DeserializeOwned
        + From<Self::Input>
        + Into<Self::Input>;
    const ASSETS: &'static [AssetBinding];
    const CLIPS: &'static [&'static str];
    fn initial() -> Self;
    fn decode_level(bytes: &[u8]) -> Option<(AssetSlotId, Self::Level, [i32; 4])>;
    fn from_level(level: Self::Level, epoch: u32, trace_mask: u32) -> Self;
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn legacy_cell(&self, x: u32, y: u32) -> u32;
    fn status(&self) -> u32;
    fn epoch(&self) -> u32;
    fn activation_boundary(&self, elapsed: u32) -> bool;
    fn advance_observed(&mut self, elapsed: u32, observe: impl FnMut(u32, Self::Input));
    fn step_observed(&mut self, observe: impl FnMut(u32, Self::Input));
    fn clear_input(&mut self);
    fn set_input(&mut self, action: u32, pressed: bool);
    fn restart(&mut self);
    fn trace_state(&self) -> wire::Trace;
    fn set_trace_mask(&mut self, mask: u32);
    fn publish_snapshot(&self, buffer: &mut [u8; wire::SNAPSHOT_SIZE]);
    fn publish_pose(&self, buffer: &mut [u8; wire::POSE_SIZE]);
    fn publish_trace(&self, buffer: &mut [u8; wire::TRACE_SIZE]);
    fn publish_collision(&self, buffer: &mut [u8; wire::collision::SIZE]);
}
