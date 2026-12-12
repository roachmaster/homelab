//! Bounded Codex metadata RPC transport (usage_rpc.py). It cannot
//! start agent turns or login.
//!
//! Processes are reached only through the injected ports below: the
//! production factory/signaler are supplied at composition (the worker
//! crate owns nix and std::process), tests use fakes. The connection
//! logic — frame/stream caps, deadline, stderr drained but never
//! retained, strict JSON — lives here.

mod codex;
mod config;
mod connection;
mod failure;
mod json;
mod port;

pub use codex::CodexMetadataRPC;
pub use config::MetadataProcessConfig;
pub use connection::{stop_rpc_process, Connection};
pub use failure::{ProviderFailure, ProviderResult};
pub use json::parse_strict_json;
pub use port::{
    GroupSignal, HostSystem, MetadataProcess, MetadataProcessFactory, ProcessPorts, SpawnSpec,
    StreamEvent, StreamKind,
};

#[cfg(test)]
#[path = "rpc_test.rs"]
pub(crate) mod tests;
