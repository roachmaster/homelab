//! The PostgreSQL backend (PostgresBackend in mcp_server.py):
//! each run uses its own connection and a READ ONLY transaction
//! that is always rolled back. Pageable statements page through
//! a portal: skip `offset` rows, then fetch `limit + 1`. No SQL
//! text is constructed around the client's statement.

mod client;
mod decode;
mod strategies;

#[cfg(test)]
mod tests;

pub use client::{Backend, Cell, Param, QueryClient, QueryOutcome, SqlQueryRequest, ToolError};
pub use decode::decode_numeric;
pub(crate) use strategies::NativeQueryClient;
