//! Optional, closed PostgreSQL HTTP proxy. Direct adapters remain independent.
mod config;
mod database;
mod notifications;
mod plan;
pub mod service;
mod store;
pub use config::{Caller, ProxyConfig};
#[cfg(any(test, feature = "test-doubles"))]
pub use database::{ProxyAudit, ProxyQuery, ProxyRows};
pub use plan::{catalog, OperationPlan, ProxyError};
#[cfg(any(test, feature = "test-doubles"))]
pub use store::register_proxy_with;
pub use store::{register_proxy, Proxy, ProxyCommand, ProxyFactory};

pub use notifications::Notifications;

#[cfg(test)]
mod tests;
