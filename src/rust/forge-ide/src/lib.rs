//! Read-only project inspection: typed tree and Rust declaration syntax summary.
//! No compiler type checking, macro execution, editor, watcher or remote service.
pub mod ast_graph;
pub mod boot;
pub mod io_client;
pub mod model;
pub mod syntax;
pub mod task;
#[cfg(feature = "yaml")]
pub mod yaml;

#[cfg(feature = "write-contract")]
pub mod managed_edit;

pub use boot as assembly;
pub use io_client as filesystem;
#[cfg(feature = "cli")]
pub use task::cli;
#[cfg(feature = "remote")]
pub use task::remote;
#[cfg(feature = "remote")]
pub use task::remote_source;
pub use task::source;
