//! Library surface for `forge-mcp-host`: typed backend selection, JSON input
//! schemas, and the transport-neutral `McpServer` handler.

mod backend;
pub mod boot;
pub mod fake;
pub mod live;
mod read_client;
pub mod server;

pub use backend::Backend;
pub use fake::FakePort;
pub use live::LivePort;
pub use rmcp::ServerHandler;
pub use server::{input_schema, McpServer};

pub use read_client::{ReadClient, ReadFuture, ReadRequest};
