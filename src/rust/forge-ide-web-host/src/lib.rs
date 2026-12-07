//! Single-user, loopback-only UI host. Native credentials never enter browser assets.
//!
//! This is a bounded synchronous HTTP/1.1 host, not a production identity service.
//! Public registration is effect-free; factory creation validates assets/TLS and
//! opens the listener. One owner constructs, uses and drops its HTTPS clients.
mod assets;
pub mod boot;
mod http;
mod projection;
mod relays;
mod service;
mod session;
mod workspace;

pub use boot::{
    load_config, register_host, HostConfig, HostError, HostLimits, NodeConfig, SessionAuth,
};
pub use http::ServeOutcome;
pub use projection::project_report;
pub use relays::{
    ChatConfig, McpPresenceConfig, StudioConfig, UsageConfig, WorkConfig, WorkMode,
};
pub use service::{Host, HostFactory, InspectionPort};
