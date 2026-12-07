//! Explicit local application composition, not another core container or router.
//!
//! The finite command sum belongs to this application. Every invocation, including
//! discovery, passes through the existing header-selected bridge. This synchronous
//! host runs under its process's OS credentials: its local admission policy is not
//! authentication, per-user authorization, a filesystem sandbox or remote access.
pub use forge_core::command::{
    ArgumentDescriptor, CommandDescriptor, DataType, DescribeCommand, DescriptorError, Presence,
};

mod application;
#[cfg(feature = "disk")]
mod disk;
#[cfg(feature = "jenkins")]
pub mod jenkins;
#[cfg(feature = "jobs")]
pub mod jobs;

pub use application::{
    AppError, Application, BootstrapError, Command, CommandInfo, CommandKind, LocalConfig, Output,
    RunError,
};
#[cfg(feature = "disk")]
pub use disk::DiskCommand;
#[cfg(feature = "disk")]
pub use forge_clients::disk::{
    DirectoryEntry, DirectoryListing, DiskError, DiskResponse, EntryKind, PermissionInfo,
    PermissionInspection,
};
pub use forge_clients::node::{
    NodeCommand, NodeConfig, NodeConfigError, NodeError, NodeFactories, NodeInfo, NodeRequest,
    NodeResponse, NodeState, NodeStatus,
};
pub use forge_core::ingress::RouteKey;

/// Local command-line parsing, console I/O and presentation.
pub mod terminal;
pub use terminal::{console, format_output, help, parser, run};
