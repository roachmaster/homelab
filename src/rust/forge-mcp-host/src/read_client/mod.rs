//! PostgreSQL read client contract and strategies for the MCP host.

mod port;
mod strategies;

pub use port::{ReadClient, ReadFuture, ReadRequest};
pub(crate) use strategies::PostgresReader;
