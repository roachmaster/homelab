//! Portable Forge IDE UI state machine, bookmarks, editing, source windows,
//! bounded report projections, and Agents workspace state.

mod agents;
mod bookmark;
mod dispatch;
mod edit;
mod projection;
mod source;
mod state;

#[cfg(test)]
mod tests;

pub use projection::name_label;
pub use state::{Output, Phase, UiModel};
