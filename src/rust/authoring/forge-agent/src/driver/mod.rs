//! The agent-driver fixture benchmark: command_policy (the fixed
//! command grammar) and benchmark (fixture checking + scoring).

pub mod benchmark;
pub use crate::boot::driver as boot;
pub mod command_policy;
