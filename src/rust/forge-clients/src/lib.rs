//! Unified `IoClient` facade crate for Forge with boot-time core selection.

pub mod boot;
#[cfg(feature = "cargo")]
pub mod cargo;
#[cfg(feature = "disk")]
pub mod disk;
#[cfg(feature = "fifo")]
pub mod fifo;
#[cfg(feature = "git")]
pub mod git;
#[cfg(feature = "ip")]
pub mod ip;
#[cfg(feature = "kill")]
pub mod kill;
#[cfg(feature = "make")]
pub mod make;
#[cfg(feature = "node")]
pub mod node;
#[cfg(feature = "nodejs")]
pub mod nodejs;
#[cfg(feature = "pg")]
pub mod pg;
#[cfg(feature = "process")]
pub mod process;
#[cfg(feature = "python")]
pub mod python;
#[cfg(feature = "rclone")]
pub mod rclone;
#[cfg(feature = "rustc")]
pub mod rustc;
pub mod spy;
#[cfg(feature = "ssh")]
pub mod ssh;
#[cfg(feature = "systemd")]
pub mod systemd;
#[cfg(feature = "process")]
pub mod tool;
#[cfg(feature = "trunk")]
pub mod trunk;

pub use boot::{register, Clients, FacadeConfig, FacadeError, FacadeFactory, FacadeProvider};
#[cfg(feature = "cargo")]
pub use cargo::{CargoClient, CargoOps, CargoPolicy};
#[cfg(feature = "disk")]
pub use disk::{DiskOps, DiskService};
#[cfg(feature = "fifo")]
pub use fifo::{FifoClient, FifoOps, FifoPolicy};
#[cfg(feature = "git")]
pub use git::{GitClient, GitError, GitOps, GitPolicy, GitRepo};
#[cfg(feature = "ip")]
pub use ip::{IpClient, IpOps, IpPolicy};
#[cfg(feature = "kill")]
pub use kill::{KillClient, KillOps, KillPolicy, Signal};
#[cfg(feature = "make")]
pub use make::{MakeClient, MakeOps, MakePolicy};
#[cfg(feature = "node")]
pub use node::{NodeOps, NodeService};
#[cfg(feature = "nodejs")]
pub use nodejs::{NodeJsClient, NodeJsOps, NodeJsPolicy};
#[cfg(feature = "pg")]
pub use pg::{PgClient, PgOps, PgPolicy};
#[cfg(feature = "process")]
pub use process::{ProcessCall, ProcessOps, ProcessService};
#[cfg(feature = "python")]
pub use python::{PythonClient, PythonOps, PythonPolicy};
#[cfg(feature = "rclone")]
pub use rclone::{RcloneClient, RcloneOps, RclonePolicy};
#[cfg(feature = "rustc")]
pub use rustc::{RustcClient, RustcOps, RustcPolicy};
pub use spy::{SpyEntry, SpyIoClient, SpyRecorder};
#[cfg(feature = "ssh")]
pub use ssh::{SshClient, SshOps, SshPolicy};
#[cfg(feature = "systemd")]
pub use systemd::{SystemdClient, SystemdOps, SystemdPolicy};
#[cfg(feature = "process")]
pub use tool::BoundedText;
#[cfg(feature = "trunk")]
pub use trunk::{TrunkClient, TrunkOps, TrunkPolicy};
