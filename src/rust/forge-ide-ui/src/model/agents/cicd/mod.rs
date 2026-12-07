//! Owned correlation-scoped Jenkins CI/CD runs, interactive stage dots,
//! per-agent persistent branch state, and bounded stage Errors/Tests/Console inspector.

mod format;
mod reader;
mod state;

#[cfg(test)]
mod tests;

pub(super) use state::{CicdStageRef, CicdState};
