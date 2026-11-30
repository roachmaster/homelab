//! Unified `IoClient` facade crate for Forge with boot-time core selection.

pub mod boot;
#[cfg(feature = "cargo")]
pub mod cargo;
#[cfg(feature = "disk")]
pub mod disk;
#[cfg(feature = "git")]
pub mod git;
#[cfg(feature = "make")]
pub mod make;
#[cfg(feature = "node")]
pub mod node;
#[cfg(feature = "nodejs")]
pub mod nodejs;
#[cfg(feature = "process")]
pub mod process;
#[cfg(feature = "python")]
pub mod python;
pub mod spy;
#[cfg(feature = "process")]
pub mod tool;
#[cfg(feature = "trunk")]
pub mod trunk;

pub use boot::{register, Clients, FacadeConfig, FacadeError, FacadeFactory, FacadeProvider};
#[cfg(feature = "cargo")]
pub use cargo::{CargoClient, CargoOps, CargoPolicy};
#[cfg(feature = "disk")]
pub use disk::{DiskOps, DiskService};
#[cfg(feature = "git")]
pub use git::{GitClient, GitError, GitOps, GitPolicy, GitRepo};
#[cfg(feature = "make")]
pub use make::{MakeClient, MakeOps, MakePolicy};
#[cfg(feature = "node")]
pub use node::{NodeOps, NodeService};
#[cfg(feature = "nodejs")]
pub use nodejs::{NodeJsClient, NodeJsOps, NodeJsPolicy};
#[cfg(feature = "process")]
pub use process::{ProcessCall, ProcessOps, ProcessService};
#[cfg(feature = "python")]
pub use python::{PythonClient, PythonOps, PythonPolicy};
pub use spy::{SpyEntry, SpyIoClient, SpyRecorder};
#[cfg(feature = "process")]
pub use tool::BoundedText;
#[cfg(feature = "trunk")]
pub use trunk::{TrunkClient, TrunkOps, TrunkPolicy};
