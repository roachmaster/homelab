//! MCP protocol layer: transport-neutral `McpServer` handler and tool argument schemas.

mod handler;
mod schema;

#[cfg(test)]
mod tests;

pub use handler::{_unused, McpServer};
pub use schema::input_schema;
