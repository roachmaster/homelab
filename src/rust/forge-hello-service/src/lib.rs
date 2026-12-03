//! Minimal stateless HTTP service for verifying the `build -> chart -> k3s deploy -> verify` loop.

pub mod boot;
pub mod config;
pub mod http;

pub use config::{parse_args, HelloConfig};
pub use http::HelloServer;
