//! Owned coding-task and usage UI state. Network/DOM work stays at typed ports.

mod capabilities;
mod cards;
mod cicd;
mod delivery;
mod dispatch;
mod history;
mod lifecycle;
mod pipeline_diagram;
mod presentation;
mod project_detail;
mod project_header;
mod reducers;
mod stage_diagram;
mod state;
mod triage;
mod workflow;

#[cfg(test)]
mod tests;

pub(super) use state::{text, visible, Agents, Direction, Pane, USAGE_PAGE};
