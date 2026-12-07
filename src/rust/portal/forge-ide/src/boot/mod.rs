//! Public reusable registration. Configuration is checked without native I/O;
//! the selected factory opens the root only after the host freezes registration.

mod config;
mod error;
mod factory;
mod registration;

#[cfg(all(unix, feature = "managed-writes"))]
pub use config::ManagedWriterConfig;
pub use config::{AstGraphConfig, IdeConfig, ProjectAlias};
pub use error::AssemblyError;
#[cfg(all(unix, feature = "managed-writes"))]
pub use factory::ManagedWriterFactory;
pub use factory::{AstGraphFactory, InspectFactory, ProjectFactories};
#[cfg(all(unix, feature = "managed-writes"))]
pub use registration::register_managed_writers;
pub use registration::{register_ast_graph, register_ide, register_projects};
