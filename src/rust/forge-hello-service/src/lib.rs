//! Minimal stateless HTTP service for verifying the `build -> chart -> k3s deploy -> verify` loop.

pub mod boot;
pub mod http;

pub use boot::config;
pub use config::{parse_args, HelloConfig};
pub use http::HelloServer;
