//! Optional, closed PostgreSQL HTTP proxy. Direct adapters remain independent.
mod config;
mod notifications;
mod plan;
pub mod service;
mod store;
#[cfg(any(test, feature = "test-doubles"))]
pub use crate::io_client::{ProxyAudit, ProxyQuery, ProxyRows};
pub use config::{Caller, ProxyConfig};
pub use plan::{catalog, OperationPlan, ProxyError};
#[cfg(any(test, feature = "test-doubles"))]
pub use store::register_proxy_with;
pub use store::{register_proxy, Proxy, ProxyCommand, ProxyFactory};

pub use notifications::Notifications;

#[cfg(test)]
#[path = "tests/integration.rs"]
mod tests;

pub(crate) use config::passwords;
