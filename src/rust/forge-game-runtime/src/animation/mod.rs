//! Local presentation derived from this tick's resolved motion.

mod animator;
mod model;
#[cfg(test)]
mod tests;

pub(crate) use animator::Animator;
pub use model::{AnimationTiming, PlayerPose};
