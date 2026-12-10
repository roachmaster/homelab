//! Authenticated MCP ingress (`forge_drive_packet_notify`) to the runner's
//! canonical `/forge/v1/dispatch` (`drive.packet.notify`) route.

mod notifier;

#[cfg(test)]
mod tests;

pub use notifier::Config;
pub(crate) use notifier::{tool_json, Notifier};
