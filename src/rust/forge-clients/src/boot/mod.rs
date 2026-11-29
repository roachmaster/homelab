//! Composition-root bootstrap registration and [`FacadeProvider`] for `forge-clients`.

mod modules;

#[cfg(feature = "disk")]
pub use crate::disk::DISK_BINDING;
#[cfg(feature = "git")]
pub use crate::git::GIT_BINDING;
#[cfg(feature = "node")]
pub use crate::node::NODE_BINDING;
#[cfg(feature = "process")]
pub use crate::process::PROCESS_BINDING;

#[cfg(feature = "disk")]
pub use modules::config::DiskCoreMode;
#[cfg(feature = "git")]
pub use modules::config::GitConfig;
#[cfg(feature = "node")]
pub use modules::config::NodeCoreMode;
#[cfg(feature = "process")]
pub use modules::config::ProcessCoreMode;
pub use modules::config::{CoreMode, FacadeConfig, FacadeError, SpyInner};
pub use modules::provider::{
    register, Clients, FacadeFactory, FacadeProvider, FACADE_BINDING, GROUP_ID,
};
