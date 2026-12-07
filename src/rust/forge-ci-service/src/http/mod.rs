//! Authenticated loopback-only HTTP/1.1 front door and read-only build history view.

mod server;

pub use server::{bind_loopback, serve, token_fingerprint};
