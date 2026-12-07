//! Upstream loopback HTTP relays for workspace persistence, Studio, Work, Usage, and MCP presence.

pub(crate) mod chat;
pub(crate) mod presence;
pub(crate) mod studio;
pub(crate) mod usage;
pub(crate) mod work;

#[cfg(test)]
mod tests;

pub use chat::ChatConfig;
pub use presence::McpPresenceConfig;
pub use studio::StudioConfig;
pub use usage::UsageConfig;
pub use work::{WorkConfig, WorkMode};
