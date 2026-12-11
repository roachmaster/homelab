//! Bounded edge HTTP/1.1 webhook adapter (`forge-github-ingress`) forwarding
//! verified GitHub `push` events through `POST /forge/v1/dispatch`.

pub mod config;
pub mod server;

pub use config::GitHubIngressHttpConfig;
pub use server::{GitHubIngressHttpServer, UreqFrontDoorClient, WEBHOOK_PATH};

#[cfg(test)]
mod tests;
