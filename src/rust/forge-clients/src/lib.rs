//! Unified `IoClient` facade crate for Forge with boot-time core selection.

pub mod boot;
#[cfg(feature = "disk")]
pub mod disk;
#[cfg(feature = "git")]
pub mod git;
#[cfg(feature = "node")]
pub mod node;
#[cfg(feature = "process")]
pub mod process;
pub mod spy;

pub use boot::{register, Clients, FacadeConfig, FacadeError, FacadeFactory, FacadeProvider};
#[cfg(feature = "disk")]
pub use disk::{DiskOps, DiskService};
#[cfg(feature = "git")]
pub use git::{GitClient, GitError, GitOps, GitPolicy, GitRepo};
#[cfg(feature = "node")]
pub use node::{NodeOps, NodeService};
#[cfg(feature = "process")]
pub use process::{ProcessCall, ProcessOps, ProcessService};
pub use spy::{SpyEntry, SpyIoClient, SpyRecorder};
