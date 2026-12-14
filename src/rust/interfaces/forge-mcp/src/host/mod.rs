//! Library surface for `forge-mcp-host`: typed backend selection, JSON input
//! schemas, and the transport-neutral `McpServer` handler.

mod backend;
pub mod boot;
pub mod cli;
mod read_client;
pub mod server;

pub use backend::{fake, live, Backend, FakePort, LivePort};
pub use read_client::{ReadClient, ReadFuture, ReadRequest};
pub use rmcp::ServerHandler;
pub use server::{input_schema, McpServer};
