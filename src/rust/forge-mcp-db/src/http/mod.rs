//! The HTTP transport (Handler + Server in mcp_server.py):
//! thread-per-connection HTTP/1.1 with keep-alive, Python's
//! consume-request-body alignment discipline, host/origin
//! admission, bearer authentication with the failure limiter,
//! and the route table. OAuth routes live in `oauth_routes`.

mod forge_dispatch;
mod framing;
mod oauth_routes;
mod server;

#[cfg(any(test, feature = "test-doubles"))]
pub mod test_support;

#[cfg(test)]
mod tests;

pub use oauth_routes::{error_page, parse_params};
pub use server::{handle_connection, serve};
