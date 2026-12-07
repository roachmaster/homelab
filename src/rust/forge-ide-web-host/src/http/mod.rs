//! Portal HTTP/1.1 adapter backed by the reusable `forge-web-host` loopback server core.

mod adapter;

pub use forge_web_host::http::ServeOutcome;
pub(crate) use adapter::{serve, serve_next};
