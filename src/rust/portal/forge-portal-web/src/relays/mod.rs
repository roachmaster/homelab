//! Upstream loopback HTTP relays for workspace persistence, Studio, Work, Usage, and MCP presence.

pub(crate) mod chat;
pub(crate) mod presence;
#[cfg(feature = "studio-mount")]
pub(crate) mod studio;
pub(crate) mod usage;
pub(crate) mod work;

#[cfg(test)]
mod tests;

pub use chat::ChatConfig;
pub use presence::McpPresenceConfig;
#[cfg(feature = "studio-mount")]
pub use studio::StudioConfig;
pub use usage::UsageConfig;
pub use work::{WorkConfig, WorkMode};
