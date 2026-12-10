//! Homelab MCP server: read-only PostgreSQL tools over MCP
//! Streamable HTTP (Rust port of src/resources/deploy/mission-control/
//! mcp-postgres). Static bearer tokens, a built-in OAuth 2.1
//! authorization server, and connection presence.

pub mod app;
pub mod auth;
pub mod backend;
pub mod boot;
pub mod config;
pub mod http;
pub mod oauth;
pub mod presence;
pub mod sql_guard;
pub mod util;

pub mod task_read;

pub mod credential_admin;
pub mod credential_command;
pub mod credential_store;

mod credential_file;
mod dispatch_wire;
mod drive_packet;
mod postgres_admin;

mod task_control;
mod task_submit;
pub use task_submit::{SubmitClient, SubmitRequest, SubmitResponse, SubmitTransportError};
