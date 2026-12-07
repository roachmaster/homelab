//! Animation timing configuration and published player pose view.

use crate::physics::MotionPhase;

#[derive(Clone, Copy, Debug)]
pub struct AnimationTiming {
    pub idle: [u32; 1],
    pub walk: [u32; 4],
    pub jump: [u32; 12],
    pub crouch: [u32; 4],
}

impl Default for AnimationTiming {
    fn default() -> Self {
        Self {
            idle: [240],
            walk: [105, 85, 105, 85],
            jump: [105, 50, 50, 50, 50, 50, 50, 50, 50, 80, 80, 100],
            crouch: [80, 300, 80, 85],
        }
    }
}

impl AnimationTiming {
    pub(crate) fn valid(self) -> bool {
        self.idle
            .into_iter()
            .chain(self.walk)
            .chain(self.jump)
            .chain(self.crouch)
            .all(|duration| (1..=60_000).contains(&duration))
    }
}

/// Pose to join with the completed tick and the stable player ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlayerPose {
    pub entity_id: u16,
    pub phase: MotionPhase,
    pub frame: u32,
    pub left: bool,
    pub grounded: bool,
    pub contacts: u8,
}
