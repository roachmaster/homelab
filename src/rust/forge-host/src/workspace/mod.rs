//! Workspace host: the installed supervisor, the coordinator wake socket,
//! and the JetStream subscription that wakes it.
//!
//! Crate-root paths `workspace_supervisor`, `workspace_wake`, and
//! `workspace_subscription` stay as re-exports from `lib.rs`.

pub mod subscription;
pub mod supervisor;
pub mod wake;
