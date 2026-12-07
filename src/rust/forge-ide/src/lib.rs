//! Read-only project inspection: typed tree and Rust declaration syntax summary.
//! No compiler type checking, macro execution, editor, watcher or remote service.
pub mod ast_graph;
pub mod boot;
#[cfg(feature = "cli")]
pub mod cli;
pub mod io_client;
pub mod model;
pub mod syntax;
pub mod task;
#[cfg(feature = "yaml")]
pub mod yaml;

#[cfg(feature = "remote")]
pub mod remote;

#[cfg(feature = "remote")]
pub mod remote_source;

#[cfg(feature = "write-contract")]
pub mod managed_edit;

pub use boot as assembly;
pub use io_client as filesystem;
pub use task::source;
